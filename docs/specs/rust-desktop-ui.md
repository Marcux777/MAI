# Especificação VSDD: interface desktop do MAI em Rust

- **Revisão:** 5 (2026-11-26). **Estado:** `rascunho`, sem revisão independente. Nada aqui está aprovado. A implementação só começa depois da revisão independente desta revisão (REV-1).
- **Responsável:** VSDD Architect.
- **Contrato:** decisões do usuário de 2026-11-25 (mensagem 1666; o texto integral ficava em `~/OpenBot/Shared/specs/mai-rust-goal/DECISOES.md`, apagado em 2026-12-08), que prevalecem sobre esta spec. A decisão anterior "Tudo em Rust" (pergunta da seq. 1611) continua valendo.
- **Fechamento:** os critérios estão **só** em `docs/specs/rust-migration-closure.md` (matriz normativa). Aqui ficam os requisitos (UI-*), e a matriz os cita pelo ID.
- **Base:** `docs/specs/rust-backend-migration.md` rev. 18 (núcleo, com o §A0 de proteção dos acervos). Repositório em HEAD `8e9f7c8`, com working tree não commitado.
- **Referência de comportamento:** `src/mai_qt/` do working tree, **com** o redesenho não commitado do usuário (9 arquivos alterados, +1987/−409; arquivos novos `icons.py` e `widgets/covers.py`). Cópia congelada: `~/OpenBot/Shared/specs/mai-rust-goal/baseline-python-2026-11-25/` (172 arquivos; `SHA256SUMS` com SHA-256 `4ff709cc…37b6`; nenhum teste executado; ver EQ-1), apagada em 2026-12-08; o Python commitado segue no commit `c8f7741`, sem o redesenho não commitado.
- **Mudanças da rev. 5 (sobre a rev. 4, SHA-256 `9e567120…046fb`):** `$T` em `/var/tmp` no comando de widget e no baseline (Segurança seq. 1755, item 6); custo da opção (b) na D15 (VSDD seq. 1741, V5); tabela desta rodada e conflitos no §10 (a da rodada 3 foi para o registro, §E). Nada mais muda.
- **Mudanças da rev. 4 (sobre a rev. 3, SHA-256 `87832c66…e52f`):** correção pontual (VSDD seq. 1720; Segurança seq. 1722): comando de widget com `CARGO_HOME` e `RUSTUP_HOME`; limites do EPUB coerentes (Segurança 9); nova decisão pendente D15; tabela desta rodada no §10 (a da rodada 2 foi para o registro, §D). Nada mais muda.
- **Mudanças da rev. 3 (sobre a rev. 2, SHA-256 `86b755ef…afa739`):** correções da rodada 2 (VSDD seq. 1693: B-1, B-2, N1–N10; Segurança seq. 1696: 1–9), com a tabela no §10. Leitor de EPUB por subconjunto saneado (UI-F8); modo remoto normativo e condicional (§5.4); procedimento do baseline (§7.1); fatia A0 antes de tudo (§8); trava no inode (§4.1); D13 e D14 novas. A tabela da rodada 1 foi para o registro (`rust-backend-migration-history.md` §C).
- **Mudanças da rev. 2 (sobre a rev. 1, SHA-256 `4211e391…cf03`):** decisões D1, D2, D5 e D6 registradas como do usuário; critérios levados para a matriz única (VSDD B2); acervos com dois candidatos, inspeção somente leitura e abertura como escrita autorizada (VSDD B1, B4; Segurança 1672, itens 1 e 2); itens 4 a 11 da Segurança como requisitos; testes-oráculo distribuídos por fatia (B3); método de desempenho fixado (B6); comparação de toolkits e autodesafio da rev. 1 reduzidos (B7); D3, D4, D7 e D8 pendentes, sem presumir remoção. A tabela achado→correção está no §10.

## 0. O que esta spec substitui na rev. 13/14 da spec de base

| Item | Destino |
| --- | --- |
| REQ16: "Qt acessado só por HTTP/WS"; "Python continua na UI e nos testes"; mudanças obrigatórias no Qt; configuração gerenciada B1 | Substituídos por esta spec (§4, §5) |
| Socket herdado, MB1–MB11, BC1–BC9 | Sem uso na arquitetura no próprio processo; o que sobrevive está no §6 |
| N16.3, N16.6 e a parte `MAI_MANAGED_PARENT_PID` de N16.4 | Sem consumidor; destino em D7 (pendente) |
| R16.1–R16.14, M1–M12, ordem da Fatia 4, testes nomeados de `tests/qt/` | Registro (`rust-backend-migration-history.md`); o fechamento é a matriz |
| Diagrama §2.1 da spec de base (seta do PySide6 para a API) | Substituído pelo §4.2 |

O rascunho Python da fatia 3a (`src/mai_qt/managed_config.py`, `tests/qt/`) foi cancelado e não tem uso aqui.

## 1. Classificação

- **Nível 2 (crítico):** a interface abre e pode migrar bancos reais, apaga e move arquivos, roda auxiliares sobre arquivos não confiáveis e substitui uma interface compartilhada. Exige revisão independente (VSDD) desta spec e de cada fatia, mais revisão de Segurança onde a matriz indica.
- **F0** para a interface: testes, testes sem tela, verificação diferencial (EQ-3) e mutação nas propriedades de segurança e nas escritas.
- **F1 dispensado:** não há máquina de estados concorrente nova. Fila, watcher e organizador são os de `TaskQueue.tla` e `Organizer.tla` (`VERIFIED_MODEL_BOUNDED`, só o modelo). A trava única do §A0 da spec de base troca o objeto travado (o inode do banco, em vez de `<dir>/.mai-worker.lock`) e mantém um dono por banco; se a implementação mudar a relação com o `OperationLock` ou a ordem de aquisição de `TaskQueue`, a dispensa cai e `TaskQueue.tla` é revisto.
- **F2 dispensado**, pelo motivo de §1.2 da spec de base.

## 2. Inventário da interface atual (referência de comportamento)

Contado em 2026-11-25: 20 arquivos `.py` em `src/mai_qt`, 6960 linhas, das quais 390 são do rascunho cancelado `managed_config.py`. Sem ele, ficam cerca de 6570.

### 2.1 Janela principal (`widgets/main_window.py`, 1588 linhas, redesenhada)

| Elemento | Comportamento de referência |
| --- | --- |
| Barra superior | Busca com ícone (`Ctrl+F`) e atraso de 300 ms (`library_page.py:344`); botões Filtros, Visualização e Inspetor (`Ctrl+I`); botão primário "Importar livros" |
| Barra lateral | Navegação com ícone e contador: Biblioteca, Importar, Organizador, Revisão, Tarefas, Métricas e Configurações (`main_window.py:571-578`). Abaixo, a árvore de coleções. Recolhe com `Ctrl+B` e se adapta à largura da janela (`_apply_responsive_layout`) |
| Lista "Lendo" | `reading_list`, os livros marcados como em leitura |
| Barra de ferramentas contextual | Muda com a página. Biblioteca: nova coleção, adicionar à coleção ou remover dela, edição em lote, marcar como lido, excluir, atualizar. Importar: enviar, varrer, iniciar ou parar o watcher. Organizador: atualizar, aplicar, desfazer. Revisão: atualizar, aceitar, rejeitar. Tarefas e Métricas: atualizar |
| Inspetor | Painel de detalhes à direita, com largura lembrada; mostra contexto quando nada está selecionado |
| Arrastar e soltar | Filtro global de arquivos soltos (`_GlobalFileDropFilter`) e sobreposição com contagem (`_DropOverlay`). Soltar arquivos importa por envio |
| Atalhos | `Delete` exclui; `F2` edita o título; `Ctrl+E` edição em lote; `Ctrl+1`/`Ctrl+2` grade ou tabela; `Ctrl+B`; `Ctrl+I`; `Ctrl+F` (`main_window.py:1034-1065`) |
| Indicador do serviço | Sondagem a cada 10 s (`main_window.py:320`), com contadores na navegação só quando o estado é real |
| Diálogo de edição em lote | Status de leitura (manter, não lido, lido), nota (manter, sem nota, valor), tags e coleção |
| Exclusão | Confirmação; opção de apagar também do disco |

### 2.2 Páginas

| Página (arquivo) | Comportamento de referência |
| --- | --- |
| Biblioteca (`widgets/library_page.py`, 857; `library_model.py`, 130) | Grade de capas com três tamanhos (`theme.py:92-96`: 88×132, 116×174, 148×222) ou tabela com as colunas Título, Autores, Ano, Págs., Idioma, Tags, Formato e Arquivo, que podem ser ocultadas (`library_model.py:7`). As duas vistas compartilham modelo e seleção. Ordenação: recentes, título A–Z/Z–A, autor, ano (`library_page.py:51-58`), também pelo cabeçalho. Filtros: formato (EPUB, PDF, MOBI, AZW3), status de leitura, coleção, sem coleção e texto. Estados carregando, vazio, sem resultado e erro com "tentar de novo" (`StatePanel`). Carga em segundo plano; a seleção sobrevive ao recarregar; duplo clique abre o leitor |
| Capas (`widgets/covers.py`, 304) | Cache LRU de 600 itens; download em segundo plano de `covers.openlibrary.org` pelo ISBN (`services.py:348`); limite de tamanho, só `image/*`, redirecionamentos limitados e bloqueio de SSRF (teste `test_cover_store_blocks_ssrf_oversize_non_image_and_loads_valid_http`); desligável com `MAI_QT_REMOTE_COVERS=0`; capa de reserva local e estável (6 tons) |
| Detalhe (`widgets/detail_panel.py`, 794) | Cabeçalho com capa e chips. Abas: Metadados (título, subtítulo, série, volume, autores, tags, ano, páginas, idioma, status de leitura, nota, avaliação externa, descrição; salvar; buscar nos provedores), IDs, Arquivos, Provedores, Histórico e Preview. Abrir arquivo no app do sistema e abrir a pasta |
| Leitor e Preview (`detail_panel.py`: `PreviewTab`, `ReaderDialog`) | PDF com `QPdfView`; EPUB como HTML em `QTextBrowser` (até 2 MB, em segundo plano) |
| Importar (`widgets/import_panel.py`, 256) | Escolher arquivos, soltar arquivos, enviar em lote com registro e erros, varrer pastas, iniciar e parar o watcher |
| Organizador (`widgets/organizer_panel.py`, 117) | Lista de manifestos e detalhe; aplicar; desfazer (enfileirados) |
| Revisão (`widgets/review_page.py`, 165) | Fila de pendências e candidatos; aceitar o candidato escolhido ou rejeitar |
| Tarefas (`widgets/tasks_page.py`, 145) | Tabela de tarefas, atualizada a cada 2 s só com a página visível |
| Métricas (`widgets/metrics_page.py`, 345) | Resumo, progresso de leitura, páginas (média, maior, horas estimadas), tamanho do acervo, formatos, tags, décadas, autores e séries |
| Configurações (`widgets/settings_page.py`, 179) | **Somente leitura** na referência: geral (idioma, tema), biblioteca (banco, uploads, pastas, watcher), metadados (provedores, timeout), OCR (ativo, idioma, máximo de páginas), organizador (template), interface (tema), API/OPDS e backup |
| Coleções (`widgets/collection_tree.py`, 192) | Árvore com contagens, "Todos" e "Sem coleção"; menu de contexto com nova coleção, nova subcoleção, renomear, excluir e atualizar |
| Tema (`theme.py`, 265; `icons.py`, 174) | Tema "editorial": tokens de cor, espaçamento, raios e tipografia (sans e serif com fontes de reserva); ícones desenhados em código; qt-material só como opção legada |
| Início (`app.py`, 63) | Aplica o esquema pelo Python (`apply_schema()`), lê `.env`, sobe o `uvicorn` como processo filho (`backend_runner.py`) e trata SIGINT/SIGTERM |

### 2.3 Fluxos de dados atuais

- Livros, detalhe, edição, exclusão, estatísticas e coleções: **SQLAlchemy direto** no banco (`services.py`: `LibraryService`, `CollectionService`; importa `mai.*`).
- Revisão, organizador, importação, watcher, tarefas e provedores: HTTP para o `mai-api` Python (`services.py:154-245`, `BackendClient`), em `MAI_API_URL` quando definido (`services.py:161`, `backend_runner.py:32`): é o **modo remoto** de hoje (D3).
- Social: não há tela no Qt. A importação Goodreads existe na API (`POST /social/goodreads/import`) e na CLI (`mai-social`; `src/mai/social/`), e entra na equivalência (EQ-2, U5).
- Dois acervos candidatos, ambos de 196 608 bytes, conferidos só com `ls`, sem abrir: `~/.mai/data/mai.db` (app empacotado, quando `var/data/mai.db` não existe no diretório atual; `src/mai/core/config.py:59-62`; 21/11 20:51) e `<repo>/var/data/mai.db` (app rodado a partir do repositório; 21/11 19:40). Os dois podem ser legítimos (decisão 1 do usuário).
- `pages/simple_pages.py` é só um marcador de posição.

### 2.4 Oráculo de nomes

Os testes não commitados `tests/test_qt_redesign.py` (26), `tests/test_qt_flows.py` (4) e `tests/test_qt_smoke.py` (4) descrevem o comportamento de referência. O §8 distribui cada um por fatia, com o mesmo nome em Rust. `test_tokens_follow_spec` trata dos tokens de desenho do tema, não de credenciais. A correspondência fica também em `tests/equivalence/MAPA.md` (EQ-2).

## 3. Toolkit: GTK4 (decisão do usuário, mensagem 1666)

- **Escolha:** GTK4 por `gtk4-rs`, integrado ao aplicativo, sem libadwaita. Usar libadwaita exige justificativa registrada (DEP-1).
- **Por que serve à referência:** `GtkColumnView` e `GtkGridView` virtualizados (tabela e grade de capas), `GtkDropTarget` com `gdk::FileList` no Wayland, acessibilidade por AT-SPI, CSS do GTK para o tema editorial e portais para diálogo de arquivo e OpenURI.
- **Riscos a provar na U0:** teste de widget sem tela (Broadway), DnD real no Wayland, acessibilidade com o processo não inspecionável e desempenho com 10 mil itens.
- **Registro:** a comparação com Slint, egui, cxx-qt, Tauri e iced da rev. 1 (sem consulta à rede) foi para `rust-backend-migration-history.md` §B e não é normativa.

## 4. Arquitetura (decisão do usuário: GTK4 no processo, API opcional)

### 4.1 Regras

- **`mai-app`** (crate novo): serviços de aplicação sem HTTP, usados pelo desktop, pela CLI e pela API (AR-2). Módulos: `library` (listar, detalhe, editar, edição em lote, excluir com disco), `collections`, `stats`, `import` (varrer, copiar para uploads com a publicação atômica de REQ13, watcher, e os limites, extensões e saneamento de nome hoje só no HTTP; SEC-2), `organizer`, `review`, `providers`, `tasks`, `social` (importação Goodreads, hoje em `routes/social.rs` e `bin/mai-social.rs`) e a reexportação de `mai_runtime::catalog`, o único ponto que trava e abre um banco (§A0 da spec de base; entregue na A0, antes desta spec). Erros como enum com código `E_…` estável (REQ15). Não lê ambiente nem `.env`: recebe a configuração pronta.
- **`mai-api`** chama `mai-app` e fica com o que é HTTP: autenticação, redação (REQ14), multipart (REQ13), WS e OPDS. Continua como interface **opcional** (AR-4). `tests/contract` não muda durante a extração (G6).
- **Raízes de composição:** `mai-cli` (binários) e `mai-desktop`. Só elas leem configuração.
- **Interface sem SQLite e sem regra de negócio (AR-3):** `mai-desktop` e `mai-desktop-core` dependem de `mai-app` e de tipos de `mai-core::domain`, nunca de `mai-db`, `rusqlite`, `mai_core::matching` nem `mai_core::namer`.
- **Thread da interface:** nunca faz I/O de disco, banco, rede ou espera de processo. Comandos vão por canal ao runtime Tokio; resultados voltam ao laço do GLib. Cada pedido leva uma geração; resultado antigo ou de página fechada é descartado.
- **Escritor único:** `mai_runtime::catalog` trava o inode do banco (`flock` no próprio arquivo, sem seguir link, `nlink == 1`) **antes** de abrir, migrar, criar backup ou criar arquivo (§A0, item 2; matriz AC-8). Com a trava ocupada, nada é aberto ("Acervo em uso por outro processo do MAI"). Limitação registrada (L24): com o desktop aberto, não há `mai-api` no mesmo banco.

### 4.2 Componentes

```mermaid
flowchart LR
  UI["mai-desktop (GTK4)"] --> VM["mai-desktop-core (estado de tela, sem GTK)"]
  VM --> APP["mai-app (serviços e contratos)"]
  API["mai-api (HTTP/OPDS, opcional)"] --> APP
  CLI["mai-cli (binários)"] --> APP
  APP --> RT["mai-runtime"]
  APP --> DB["mai-db"]
  APP --> EXT["mai-extract"]
  APP --> PROV["mai-providers"]
  RT --> CORE["mai-core"]
  DB -.-> CORE
```

- **`mai-desktop-core`:** estado de cada tela (filtros, ordenação, seleção, estados, formulário com validação, escolha do acervo), testado sem tela.
- **`mai-desktop`:** binário GTK4; liga estado e widgets; CSS do tema; DnD; diálogos.

## 5. Requisitos da interface

### 5.1 Fluxos (UI-F)

Cada fluxo tem teste em `mai-desktop-core`, teste de widget e linha no mapa de equivalência (EQ-2).

- **UI-F1 Biblioteca:** grade e tabela sobre o mesmo modelo, com as colunas, tamanhos de capa, ordenações, filtros e estados de §2.2; seleção mantida ao recarregar; busca com atraso de 300 ms; sintaxe FTS inválida vira busca literal; 10 mil livros dentro do limite de U0(b).
- **UI-F2 Detalhe e edição:** abas e campos de §2.2; salvar; edição em lote; marcar como lido; `F2`.
- **UI-F3 Coleções:** árvore com contagens, "Todos", "Sem coleção"; criar, subcoleção, renomear (conflito na raiz com mensagem local), excluir, adicionar e remover livros.
- **UI-F4 Exclusão:** confirmação com a lista; "apagar também do disco" desmarcado por padrão e só habilitado dentro das raízes (SEC-2); resultado por arquivo; exclusão sob o `OperationLock` (REQ12).
- **UI-F5 Importar:** escolher arquivos pelo portal, soltar arquivos em qualquer lugar da janela (sobreposição com contagem), varrer pastas, iniciar e parar o watcher. Arquivos soltos são **copiados** para uploads pela publicação atômica de REQ13; o original nunca é movido nem apagado. Só arquivo local regular, sem link (SEC-2). Limites de tamanho e de quantidade por soltura mudam o comportamento de hoje, que não tem limite próprio na interface: os valores propostos (512 MiB por arquivo, 200 arquivos por soltura) dependem de D14, e a U4 não fecha sem ela.
- **UI-F6 Revisão, provedores, organizador, tarefas:** como §2.2. Aplicar e desfazer manifesto usam o organizador da Fatia 3.
- **UI-F7 Métricas:** as seções de §2.2.
- **UI-F8 Abrir e ler:** abrir no app do sistema pelo portal OpenURI, sem shell (UI-S2); abrir a pasta. PDF conforme D8, com navegação equivalente à do `QPdfView` de hoje.
  - **Leitor de EPUB (VSDD B-2):** preserva a renderização de hoje num subconjunto saneado.
    - *Referência* (`detail_panel.py:58-75`, `:213`, `:307`): documentos `ITEM_DOCUMENT` na ordem do manifesto, concatenados com `<hr/>`, até 2 MB; mensagem "(EPUB sem conteúdo renderizável)" quando vazio; HTML mostrado por `QTextBrowser.setHtml`.
    - *Rust:* mesma ordem, mesmo separador, mesmo limite e mesma mensagem, mostrados num `GtkTextView` com marcas de formatação. Elementos: `h1`–`h6`, `p`, `div`, `span`, `br`, `hr`, `blockquote`, `pre`, `code`, `ul`/`ol`/`li`, `dl`/`dt`/`dd`, `em`/`i`, `strong`/`b`, `u`, `s`, `sub`, `sup` e tabelas simples (linhas e células alinhadas por tabulação). Atributo `style` só com `font-weight`, `font-style`, `text-decoration`, `text-align` e `font-size` (entre 0,75 e 2 em). Links aparecem como texto, nunca seguidos. Imagens só de dentro do próprio EPUB, PNG ou JPEG conferidos pela assinatura, até 4096×4096 pixels e 5 MiB cada, e no máximo 64 megapixels somados por documento exibido.
    - *Nunca:* script, `iframe`, `object`, `embed`, `form`, `svg`, recurso remoto, `@import`, CSS externo ou de `<style>`, nem `on*`.
    - *Análise:* `quick-xml` (já no workspace, sem dependência nova); documento que não é XML válido cai para texto simples, com aviso. Limite de descompressão por item: 2 MB para documentos e 5 MiB para imagens; total de 20 MB por EPUB (Segurança seq. 1722, item 9). Referências são normalizadas a partir do documento: `..` relativo vale se o resultado ficar dentro do EPUB; caminho absoluto ou que saia do EPUB é ignorado.
    - *O que pode se perder em relação ao Qt* (o `QTextBrowser` aplica mais CSS e tolera HTML malformado; se ele mostra imagens internas não foi conferido em execução): cor e demais propriedades de CSS fora da lista, SVG, documentos malformados (viram texto) e layout fiel de tabelas. Isso é a decisão pendente **D13**; a U6 não fecha sem ela.
- **UI-F9 Configurações editáveis:** os campos de §2.2. Trocar de banco segue o mesmo fluxo de UI-C3 (consentimento e cópia; VSDD B4). Trocar raízes exige "Aplicar e reiniciar os serviços" (para fila e watcher, solta a trava, reabre). Caminho relativo é recusado.
- **UI-F10 Atalhos:** os de §2.1.
- **UI-F11 Capas:** cache LRU em memória e em disco privado; download só depois de D11, só de `https://covers.openlibrary.org`, sem redirecionamento para outro host, com o uso de proxy do ambiente conforme D11 (hoje o Qt usa o proxy do ambiente; desligá-lo é mudança de comportamento), conexão no IP validado (não loopback, privado ou link-local), só JPEG ou PNG conferidos pela assinatura, até 2 MiB e 4096×4096 pixels, timeout de 6 s (SEC-5). Reserva local estável.
- **UI-F12 Tema:** tokens de `theme.py` e ícones equivalentes aos de `icons.py`; tema alternativo só por opção explícita (equivalente ao qt-material opcional de hoje) (VIS-1).

### 5.2 Acervos e configuração (UI-C)

- **UI-C1 Locais (XDG):** configuração `$XDG_CONFIG_HOME/MAI/desktop.toml` (`0600`); dados `$XDG_DATA_HOME/MAI/` (`0700`) com `data/`, `uploads/` e `backups/`; cache `$XDG_CACHE_HOME/MAI/` (`0700`); log `$XDG_STATE_HOME/MAI/logs/desktop.log` (`0600`, até 1 MiB, uma rotação).
- **UI-C2 Permissões (C10):** a cada início, cada diretório acima: dono igual ao UID, não é link, modo `0700`; falha impede o início. `umask(0o077)` antes de abrir arquivos. Efeito colateral aceito: arquivos copiados para uploads nascem privados.
- **UI-C3 Escolha do acervo (C11; decisão 1 do usuário):**
  1. **Candidatos:** o app mostra `~/.mai/data/mai.db` (app empacotado antigo), o `MAI_DB_PATH` do ambiente (se absoluto) e os caminhos já configurados, cada um com origem, caminho, tamanho e data, conferidos só por `lstat`. O app instalado não embute o caminho do repositório nem varre o disco. Um banco de repositório, como `<repo>/var/data/mai.db` (o app antigo rodado do repositório usa `var/data/mai.db` relativo ao diretório atual, `src/mai/core/config.py:59-62`), entra por "Escolher outro arquivo…", e o texto da tela diz isso. Com mais de um candidato, o app avisa que todos podem ser legítimos. **Nenhum fica pré-selecionado** (AC-2).
  2. **Inspeção somente leitura (opcional, só se o usuário pedir para aquele arquivo; AC-3):** pelo `mai_runtime::catalog`, conforme o §A0, item 5, da spec de base: o SQLite nunca abre o original; recusa com `-journal` pendente; compara identidade e SHA-256 de banco, `-wal` e `-journal` antes e depois; nunca inspeciona um banco aberto no próprio processo; abre a cópia sem confiar no esquema. Mostra quantidade de livros e obras, os 5 títulos mais recentes, data da última inclusão, presença de `-wal` (sinal de app antigo aberto) e formato do índice de busca. Se algo mudou durante a cópia, avisa "o banco mudou; o app antigo pode estar aberto".
  3. **Usar o acervo escolhido (escrita; AC-4, AC-11):** abrir com o núcleo pode aplicar o esquema, ligar o WAL e migrar o FTS (REQ5). Se a inspeção indicar mudança estrutural, o app pede autorização específica, que mostra o caminho, diz o que vai mudar e exige marcar "fechei o app antigo do MAI" (ele ignora a trava; L25). Depois faz a cópia verificada do §A0, item 6, em `$XDG_DATA_HOME/MAI/backups/`, e só então migra. Abrir o original pelo SQLite pode criar `-wal`/`-shm` na pasta dele; isso só ocorre depois da autorização.
  4. **Criar acervo novo:** só por escolha explícita, num caminho que **não** existe (arquivo existente ⇒ recusa).
  5. **Inícios seguintes:** banco configurado e ausente é erro, com as mesmas opções; nunca vira banco novo. Configuração corrompida ou ilegível é erro, sem regravar.
  6. **Banco e pasta externos:** dono igual ao UID, arquivo regular, não é link, pasta sem escrita por outros (`mode & 0o022 == 0`); falha ⇒ recusa com mensagem local.
  7. `MAI_DB_PATH` relativo é ignorado com aviso visível. Trava ocupada ⇒ "Acervo em uso por outro processo do MAI".
  8. Nunca move, renomeia, mescla ou apaga banco (AC-1).
- **UI-C4 Ambiente e segredos (SEC-1):** o desktop não lê `.env`. O ambiente só semeia caminhos absolutos na primeira execução (`MAI_DB_PATH`, `MAI_UPLOAD_DIR`, `MAI_WATCH_PATHS`, `MAI_LIBRARY_DIR`, `MAI_ORGANIZER_ROOTS`, `MAI_ALLOWED_SOURCE_ROOTS`). No início de `main`, antes de threads ou subprocessos, `MAI_GOOGLE_BOOKS_KEY` é lida para a memória e removida do ambiente, e nunca é gravada. O desktop ignora variáveis que redirecionam provedores ou mudam fila e extração (`MAI_*_BASE_URL`, `MAI_PROVIDER_TIMEOUT`, `MAI_TASK_MAX_ATTEMPTS`, `MAI_PDF_*`, `MAI_DISABLE_WATCHER`, `DISABLE_WATCHER` e `MAI_EBOOK_CHARS_PER_PAGE`): a configuração delas vem só de `desktop.toml`. O campo da chave é mascarado.
- **UI-C5 Raízes:** importação, watcher, organizador e exclusão em disco usam as raízes autorizadas de REQ11, montadas da configuração.
- **UI-C6 Desligamento:** fechar a janela, SIGINT ou SIGTERM param a entrada de comandos, cancelam pedidos, param watcher e fila (até 5 s) e saem; a fila se recupera no início seguinte (N16.2).

### 5.3 Segurança e privacidade (UI-S)

- **UI-S1 Auxiliares:** Poppler e OCR seguem N16.5 (fds 0, 1, 2 e o fixado; ambiente limpo; PDEATHSIG; kernel ≥ 5.11).
- **UI-S2 Abrir arquivo (SEC-3):** só caminho catalogado, absoluto, arquivo regular sem link em nenhum componente (`O_NOFOLLOW` por componente) e dentro das raízes; fora das raízes, só com confirmação explícita que mostra o caminho. Extensão do caminho resolvido em `{epub, pdf, mobi, azw, azw3}`. Aberto pelo portal, sem shell.
- **UI-S3 Temporários (SEC-4, F4-3):** cada instância cria uma pasta privada `0700` em `$XDG_RUNTIME_DIR/mai/` (ou em `TMPDIR` quando ausente) e a mantém travada com `flock` enquanto vive. `mai-pin-*`, `mai-ocr-*` e as páginas do preview ficam dentro dela. No início, a limpeza apaga só pastas da instância anterior **cuja trava esteja livre** e cujo dono seja o UID; nunca apaga arquivo de outra instância viva.
- **UI-S4 Mensagens e log:** mensagem mostrada vem de tabela local por código `E_…`; nunca erro bruto, SQL, caminho de terceiros ou chave. Log só com `level ∈ {INFO, WARN, ERROR}`, `event ~ ^[a-z_]{1,64}$` e `code ~ ^E_[A-Z0-9_]{1,64}$`. Vale desde a U1 (SEC-6).
- **UI-S5 Ganchos de teste:** falhas provocadas e dublês só por feature de Cargo (`test-hooks`), nunca por ambiente ou configuração; ausentes no release. Desde a U1.
- **UI-S6 Proteção do processo:** `RLIMIT_CORE = 0` desde a U1. `PR_SET_DUMPABLE = 0` só se a U0(f) mostrar portais, OpenURI e acessibilidade funcionando com ele; senão, limitação registrada.
- **UI-S7 Ameaça fora do escopo (C14):** sem proteção contra malware do mesmo usuário (L23).
- **UI-S8 Preview (SEC-3):** pelo descritor fixado (N16.5); no máximo 3 páginas renderizadas por vez, 2 renderizações simultâneas, 20 megapixels por página, 10 s por página; cancelado ao trocar de livro ou fechar.
- **UI-S9 Testes:** sob E0 (matriz §1), com D-Bus de sessão privado (`dbus-run-session`), Broadway só com dados sintéticos e G0 antes e depois (AC-6, C7).

### 5.4 Modo remoto (condicional a D3; normativo se D3 = manter)

Se o usuário mantiver o modo remoto (`MAI_API_URL`, hoje em `services.py:161`), as páginas que hoje usam a API remota (revisão, organizador, importação, tarefas e provedores) a usam também no desktop Rust, e valem, cada uma com teste e mutação (Segurança 1696, item 7; antigos BC1–BC8 e C8):
- **R-1 Transporte:** `https://` com TLS validado, sem opção de desligar; `http://` só com `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1` e endereço **efetivamente conectado** loopback, privado ou link-local; senão, nada é enviado. Usuário e senha dentro de `MAI_API_URL` são recusados.
- **R-2 Proxies e redirecionamento:** proxies do ambiente ignorados; `3xx` nunca seguido.
- **R-3 Credencial:** `Authorization` só para o mesmo esquema, host e porta; nunca na URL nem em log; no máximo um `POST /auth/login` por geração de token, compartilhado por `401` simultâneos.
- **R-4 Mutação incerta:** timeout, conexão interrompida, `5xx` ou resposta ausente numa mutação nunca levam a repetição; a tela recarrega o estado antes de nova ação.
- **R-5 Erros sem eco:** mensagem de tabela local por status e código `E_…`; nunca corpo, cabeçalho, URL ou `detail`.
- **R-6 Downloads:** por `file_id`, para o cache privado (`0600`, nome gerado, extensão da lista, até 512 MiB, `.part` apagado em falha).
- **R-7 Timeouts:** conexão 2 s; leitura 10 s (130 s em upload e importação social).
Se D3 = remover, esta seção fica `NOT_APPLICABLE` e a remoção é registrada como regressão aceita pelo usuário.

## 6. Destino de N16, MB, BC e C1–C14

| Item | Destino |
| --- | --- |
| N16.1, N16.2, N16.4 (proteção do `mai-api`), N16.5 | Continuam (spec de base) |
| N16.3, N16.6, `MAI_MANAGED_PARENT_PID` | Pendentes de D7; F4-5 ou F4-6 |
| MB3 (`cwd` sem `.env`, ambiente fechado) | UI-C4 |
| MB4, BC6 | UI-S4 |
| MB9 | UI-F9 |
| MB10 | Estados de erro de UI-C3 (sem fallback para Python) |
| MB11 | UI-S6 |
| BC8 | UI-F8, UI-S2 |
| BC9 | §4.1 (thread da interface) |
| Demais MB e BC1–BC5, BC7 | Conforme D3: §5.4 (manter) ou sem uso (remover) |
| C1, C2 (desktop), C6 | SEC-8, `C [D3]` |
| C2 (`mai-api`) | F4-5, se D7 mantiver `--listen-fd` |
| C3, C4 | Atendidos no fix16 (VSDD 1660; Segurança 1672); ajustes em F4-2 |
| C5 | UI-S3, F4-3, L21 |
| C7 | UI-S9, AC-6 |
| C8 | SEC-8 e §5.4 (R-1, R-2), `C [D3]` |
| C9 | UI-S2, UI-S3, UI-S4, UI-C4 |
| C10 | UI-C1, UI-C2, UI-C4 |
| C11 | §A0 da spec de base e UI-C3 (integral) |
| C12 | PKG-2, PKG-3, PKG-5 |
| C13 | EQ-2 e U9 (mapear upload, exclusão em disco e OPDS dos testes Python apagados) |
| C14 | UI-S7, L23 |

## 7. Testes e Python (decisão 3 do usuário)

- Todos os testes passam a Rust e o Python sai no fim (U9, U10). Até lá, a suíte Python é referência de equivalência: `tests/contract` continua gate (G6) e os testes da raiz servem ao baseline (EQ-1).
- O método de equivalência está na matriz (EQ-1 a EQ-7): baseline executado na cópia congelada, mapa, comparação diferencial sobre o mesmo corpus sintético, testes por camada, interface real automática e sessão manual. Teste isolado passando não basta.
- Scripts Python (`scripts/generate_*`, `ingest_pipeline.py`, `organize_report.py`, `generate_beta_pack.py`), `packaging/mai.spec`, `pyproject.toml`, `uv.lock` e o CI em Python entram na lista da U10 e no PKG-4. Os goldens gerados por Python ficam congelados e deixam de ser regeneráveis (registrado na U10).

### 7.1 Procedimento do baseline (EQ-1; VSDD B-1)

Roda uma vez, na U0, sem rede e sem tocar nos bancos reais. Nada aqui é executado antes da revisão desta spec.

```sh
R=/home/marcusvinicus/p/MAI
B=~/OpenBot/Shared/specs/mai-rust-goal/baseline-python-2026-11-25   # apagado em 2026-12-08; procedimento só histórico
T=$(mktemp -d /var/tmp/mai-baseline.XXXXXX); mkdir -p "$T"/{base,home,cfg,data,cache,state,run,tmp}
(cd "$B" && sha256sum -c SHA256SUMS)                            # cópia íntegra
tar -xzf "$B/tree.tar.gz" -C "$T/base"
cp -a "$R/.venv" "$T/venv"                                      # interpretador e pacotes atuais
rm "$T"/venv/lib/python*/site-packages/_editable_impl_mai.pth   # tira o src/ vivo
"$T/venv/bin/python" -VV > "$T/python-version.txt"
"$T/venv/bin/python" -m pip freeze --all > "$T/freeze.txt"; sha256sum "$T/freeze.txt"
"$R/scripts/guard-real-dbs.sh" before                           # G0
run() {  # sem rede (só loopback) e sob E0, com a cópia na frente do sys.path
  (cd "$T/base" && unshare --user --map-root-user --net sh -c 'ip link set lo up && exec "$@"' sh \
    env -i PATH="$PATH" LANG=C.UTF-8 HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_DATA_HOME="$T/data" \
      XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" TMPDIR="$T/tmp" \
      PYTHONPATH="$T/base/src" QT_QPA_PLATFORM=offscreen MAI_QT_REMOTE_COVERS=0 \
      MAI_DB_PATH="$T/data/mai.db" MAI_UPLOAD_DIR="$T/data/up" "$T/venv/bin/python" "$@")
}
run -c 'import mai, mai_qt; print(mai.__file__); print(mai_qt.__file__)' | tee "$T/origin.txt"
run -m pytest -q -rs -p no:cacheprovider --rootdir="$T/base" tests --ignore=tests/qt --ignore=tests/contract 2>&1 | tee "$T/baseline.log"
"$R/scripts/guard-real-dbs.sh" after
```

- *Aceite:* as duas linhas de `origin.txt` começam com `$T/base/src/`; senão o baseline é inválido. O `guard-real-dbs.sh` é criado na A0; até lá, este procedimento não roda. O log guarda versões, freeze e seu SHA-256, comando e saída integral, e conta passados, falhos, ignorados e não coletados. Falha é registrada, não corrigida.
- *`.venv`:* é copiado, não alterado. Sua versão (Python 3.14.10) difere da do CI (3.11); a diferença fica em NR-1.
- *Rede:* `unshare --net` deixa só o loopback. Teste que dependa de rede externa falha e é listado. Os provedores do corpus de EQ-3 respondem por um dublê local com respostas gravadas (`tests/equivalence/providers/`), apontado pelas variáveis de URL de cada lado; se o Python não puder ser redirecionado, os provedores ficam desligados nos dois lados, e isso é registrado.
- *Qt:* `test_qt_*` rodam com `QT_QPA_PLATFORM=offscreen`; os `test_managed_backend_*` sobem o backend Python **da cópia** por loopback. Se algum não rodar nessas condições, é listado como excluído, com o motivo.

## 8. Fatias

Cada fatia fecha os IDs da matriz indicados, sobre candidato congelado, com G0–G12 e a revisão apontada. Sem commit sem autorização. Ordem: **A0 → F4 → U0 → U1 → … → U10**. A A0 não usa GTK4 nem depende de D3–D14; o fechamento dela depende da D15.

**Comando de teste de widget** (fixado; a U0 confirma que funciona):

```sh
CH="${CARGO_HOME:-$HOME/.cargo}"; RH="${RUSTUP_HOME:-$HOME/.rustup}"   # guardados antes do env -i (E0)
T=$(mktemp -d /var/tmp/mai-widget.XXXXXX); mkdir -p "$T"/{home,cfg,data,cache,state,run,tmp}
env -i PATH="$PATH" LANG=C.UTF-8 HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_DATA_HOME="$T/data" \
  XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" TMPDIR="$T/tmp" CARGO_HOME="$CH" RUSTUP_HOME="$RH" \
  dbus-run-session -- sh -c 'gtk4-broadwayd -u "$XDG_RUNTIME_DIR/http.sock" :7 & B=$!; GDK_BACKEND=broadway BROADWAY_DISPLAY=:7 cargo test --offline --locked -p mai-desktop -- --test-threads=1; r=$?; kill $B; exit $r'
echo "exit=$?"
```

**Método de desempenho (U0(b) e UI-F1; VSDD B6):** build `--release`; banco sintético com 10 000 livros; janela 1280×800 na sessão Wayland do usuário; um `add_tick_callback` registra o instante de cada quadro enquanto um roteiro move a rolagem de cima a baixo em 5 s. Aceite: intervalo entre quadros com p95 ≤ 33 ms e máximo ≤ 100 ms; primeira pintura da biblioteca ≤ 1 s depois do banco aberto. O roteiro e o cálculo ficam versionados com o spike.

| Fatia | Entrega | Fecha | Oráculos (nome Rust igual ao Python) e testes novos | Revisão |
| --- | --- | --- | --- | --- |
| **A0** | Proteção dos acervos nos cinco binários atuais: `mai_runtime::catalog` (§A0 da spec de base), `scripts/guard-real-dbs.sh` (G0), sem dependência nova | AC-1, AC-3 (biblioteca e `mai-init-db --check`), AC-4 a AC-10, AC-12 (D15), AC-13, AC-14, NUC-2 (trava), NUC-4 | Os `a0_*` nomeados na matriz §3.1, cada um com mutação; G6 verde com os testes de contrato ajustados para criar o banco por `mai-init-db --create` (o ajuste é registrado como divergência AC-10, sem perder asserção) | VSDD + Segurança |
| **U0** | Provisionamento (DEP-2); spike descartável em `tmp/ui-spike/`; baseline Python (EQ-1); mapa inicial (EQ-2); `rust/DEPENDENCIAS.md` | DEP-1–DEP-3, DEP-4 (D12), EQ-1, EQ-2, SEC-6 (parte U0) | (a) janela no Wayland; (b) método de desempenho; (c) DnD de 3 arquivos do gerenciador no Wayland (manual, pelo usuário); (d) teste de widget em Broadway `exit=0`; (e) rótulos na árvore AT-SPI; (f) portal, OpenURI e acessibilidade com `PR_SET_DUMPABLE=0` | VSDD + Segurança (dependências) |
| **F4** | Fechamento do lado Rust da Fatia 4 (depois da A0) | F4-1–F4-7 (F4-5/F4-6 conforme D7), NUC-1, NUC-2 | Testes de F4-2 a F4-7 | VSDD + Segurança |
| **U1** | `mai-app` (leitura, reexportando `mai_runtime::catalog`); `mai-desktop-core`; janela, barra lateral, biblioteca, busca, filtros, ordenação, inspetor somente leitura, capas de reserva, estados, escolha do acervo (UI-C1–UI-C6), log, ganchos e `RLIMIT_CORE` | AC-2, AC-3 (tela), AC-5 (desktop), AC-11, AR-1, AR-3, SEC-1 (parte), SEC-6, VIS-1 (parte), MP-4 (se o alvo existir) | `test_tokens_follow_spec`, `test_apply_theme_editorial_and_opt_out`, `test_material_theme_is_opt_in_only`, `test_font_fallbacks_always_resolve`, `test_all_icons_render`, `test_navigate_all_pages_and_indicators_only_for_real_state`, `test_main_window_navigates_all_pages`, `test_responsive_sidebar_and_inspector_collapse`, `test_grid_and_table_share_model_and_toggle`, `test_single_and_multi_selection_sync_and_inspector`, `test_search_filters_without_blocking_and_clear`, `test_refresh_runs_in_background_and_reports_loading`, `test_read_status_and_format_filters`, `test_sort_combo_and_header_keep_order_after_refresh`, `test_selection_survives_refresh`, `test_empty_library_state`, `test_error_state_and_retry`, `test_cover_fallback_is_local_and_stable`, `test_grid_with_missing_covers_paints_without_error`, `test_backend_label_reflects_state` e `test_backend_probe_updates_indicators` (indicadores do watcher e da fila), `test_fts_syntax_error_in_query_falls_back_to_literal_terms`, `test_library_page_destruction_disconnects_cover_ready`, `test_service_list_books_fmt_and_extra_column_sort_clears_combo`. Novos: um por caso de UI-C3, cada um com mutação; EQ-3 da listagem e da busca | VSDD + Segurança |
| **U2** | Editar, edição em lote, coleções | AR-2 (parte), EQ-3/EQ-4 (edição) | Novos: `flow_edit_detail_saves_and_reindexes_fts`, `flow_bulk_edit_read_status_rating_tags`, `flow_collections_crud_items_and_counts`, `flow_root_collection_duplicate_conflict`, cada um com mutação na escrita; EQ-3 depois de editar | VSDD |
| **U3** | Exclusão extraída para `mai-app` | SEC-2 (exclusão), EQ-3/EQ-4 | `test_shortcuts_f2_ctrl_i_ctrl_1_2_ctrl_e_and_delete`. Novos: `flow_delete_catalog_only_by_default`, `flow_delete_disk_only_inside_roots_reports_disk_errors`, com mutação | VSDD + Segurança |
| **U4** | Importação, watcher e tarefas extraídos para `mai-app` | SEC-2 (importação), EQ-3/EQ-4 | `test_import_upload_through_panel_with_local_api` e `test_import_scan_through_panel_with_local_api` (agora no processo). Novos: `flow_drop_copies_never_moves`, `flow_drop_rejects_symlink_nonregular_and_limits`, `flow_watcher_start_stop`, `flow_tasks_refresh_only_when_visible`; UI-S1 com auxiliar falso. Fecha só depois de D14 (e de D3, se o modo remoto ficar) | VSDD + Segurança |
| **U5** | Revisão, provedores, organizador, métricas e social extraídos para `mai-app` | EQ-3/EQ-4 (organização, rollback, revisão, metadados, social) | Novos: `flow_review_accept_and_reject`, `flow_provider_fetch_applies`, `flow_organizer_preview_apply_rollback`, `flow_metrics_match_stats`, `flow_social_goodreads_import_dry_run_and_apply`, com mutação nas escritas; testes de failpoint da Fatia 3 verdes | VSDD + Segurança |
| **U6** | Leitor, preview, abrir, capas | SEC-3, SEC-4, SEC-5 | `test_edit_metadata_and_save_then_open_reader`, `test_double_click_opens_reader`, `test_remote_covers_can_be_disabled_and_local_cover_loads`, `test_cover_store_blocks_ssrf_oversize_non_image_and_loads_valid_http`. Novos: `preview_limits_pages_pixels_time_and_cancels`, `open_refuses_symlink_and_outside_roots_without_confirmation`, `epub_reader_renders_sanitized_subset`, `epub_reader_blocks_scripts_remote_and_css`, `epub_reader_zip_limits`, `epub_reader_malformed_falls_back_to_text`, com mutação; capturas de VIS-1 do leitor com um EPUB sintético que use cada elemento. Fecha só depois de D8, D11 e D13 | VSDD + Segurança |
| **U7** | Configurações e tema | AC-5 (troca de banco), SEC-1, VIS-1 | Novos: `settings_switch_db_requires_consent_and_copy`, `settings_google_key_masked_and_never_persisted_from_env`, `settings_relative_path_refused`, `settings_apply_restarts_services`; capturas de VIS-1 revisadas pelo usuário | VSDD + Segurança |
| **U8** | Empacotamento, Docker, CI e scripts | PKG-1–PKG-5 (PKG-3 conforme D4), F4-7 se ainda aberto, MP-1 | Comandos da matriz | VSDD + Segurança |
| **U9** | `tests/contract` em Rust (`rust/crates/mai-contract`) | G7, EQ-4 | Um teste Rust por teste Python, com o mesmo nome; os mutantes do fix14 e do fix16 derrubados pela suíte Rust; `test_deltas.py` sem leitura de `src/mai/` (C13) | VSDD + Segurança |
| **U10** | Sessão manual do usuário (EQ-5); remoção do Python | EQ-5, PY-1–PY-4, REV-2 | Lista por comando mostrada antes; commit próprio só com autorização | VSDD + Segurança |

Dos 34 testes Qt não commitados, **31** têm contraparte acima: os 30 de redesenho e de fluxo mais `test_main_window_navigates_all_pages`. Os três `test_managed_backend_*` de `tests/test_qt_smoke.py` testam o backend Python gerenciado e ficam `NOT_APPLICABLE`, salvo se D3 mantiver o modo remoto.

## 9. Decisões

**Tomadas pelo usuário (mensagem 1666):** D1 (GTK4), D2 (no processo, API opcional), D5 (testes em Rust, Python removido depois da equivalência), D6 (download das crates do GTK4 e `gtk4-devel`), acervo (os dois bancos são possivelmente legítimos; escolha explícita). A D9 ("app funcional") foi substituída pelo §6 das decisões (fechamento).

**Pendentes (nenhuma decidida; nada é removido nem mudado até a decisão):**

| # | Decisão | Fato | Recomendação | Trava |
| --- | --- | --- | --- | --- |
| D3 | Modo remoto do desktop | O Qt de hoje usa `MAI_API_URL` nas páginas de revisão, organizador, importação, tarefas e provedores (`services.py:161`); biblioteca e coleções sempre leem o banco local. Remover é regressão | Decidir junto com D4. Se D4 = só API, remover, como regressão aceita pelo usuário; se o serviço `qt` ficar, manter com o §5.4 | U4, U5, U6 e a classificação de SEC-8 |
| D4 | Docker: serviço `qt` | Hoje o compose tem `qt` com o X11 do host; interface em contêiner amplia C12 | Só `mai-api` no Docker, como regressão aceita explicitamente | U8 (PKG-3) |
| D7 | Retirar código Rust sem consumidor (`--listen-fd`, `mai-fake-api`, `MAI_MANAGED_PARENT_PID`), não commitado | Com D2 tomada, não há consumidor; o código está revisado (fix14, fix16) | Retirar com F4-6 (testes migrados para `--port` sem perder asserções; código preservado em `fix14/` e `fix16/`) | Fechamento da F4 (F4-5 ou F4-6) |
| D8 | Leitor de PDF no app | O Qt de hoje tem leitor completo (`QPdfView`) | Páginas sob demanda com o `pdftoppm` (processo à parte, N16.5, limites de UI-S8), com navegação página a página. Alternativa: `pdfium` (nova dependência binária) | U6 |
| D10 | O processo de revisão também precisa ficar sem Python? | O motor VSDD externo é Python, fora do repositório | Não: não é dependência do MAI (PY-4) | Só o alcance de PY-4 |
| D11 | Capas remotas: padrão e proxy | Hoje vêm ligadas, enviam ISBN e IP ao Open Library e usam o proxy do ambiente | Perguntar antes do primeiro envio (padrão desligado até a resposta) e ignorar o proxy do ambiente, com opção explícita de proxy nas Configurações | U6 |
| D12 | Auditoria de dependências | `cargo-audit` e `cargo-deny` não estão instalados | Autorizar `cargo-deny` com versão fixada (sem privilégio) e a base RustSec. Se recusada: revisão manual da Segurança, sem checagem de falhas conhecidas (L26), com aceite do usuário | Toda fatia que muda o `Cargo.lock` (U0 em diante); a A0 e a F4 não mudam o lock |
| D13 | Perdas residuais do leitor de EPUB | O subconjunto saneado de UI-F8 não aplica todo o CSS, SVG nem HTML malformado como o `QTextBrowser` | Aceitar as perdas listadas em UI-F8. Alternativa: WebKitGTK com scripts e rede desligados (dependência grande e nova superfície), não recomendada | U6 |
| D15 | Quando pedir autorização no acervo escolhido (pergunta feita ao usuário, sem resposta) | Com o esquema em dia, importar, editar, excluir pelo catálogo, organizar, revisar e a importação social gravam sem pedir autorização (spec de base §A0, item 11) | (a) Só para mudar estrutura, SQL externo, mesclar, sobrescrever ou apagar o banco; usos normais gravam. Alternativa (b): também antes da primeira gravação de cada sessão ou comando. **Custo de (b):** a autorização exige a identidade atual do banco, que muda a cada gravação; por isso automações (scripts, Docker, tarefas agendadas) teriam de rodar `mai-init-db --check` e autorizar a cada execução, e, sem ela, o `mai-api` sobe só para leitura, sem iniciar fila, watcher nem reconciliação (VSDD seq. 1741, V5; Segurança seq. 1755) | Fechamento da A0 (matriz AC-12); a parte estrutural da A0 pode ser implementada antes |
| D14 | Limites ao soltar arquivos | A interface de hoje não limita tamanho nem quantidade | 512 MiB por arquivo e 200 por soltura, com mensagem clara; alternativa: sem limite de quantidade, só o de tamanho | U4 |

Também falta o usuário rodar `sudo dnf install gtk4-devel` (autorizado, não executado), o que trava a U0.

## 10. Achados da rodada 4 e correções (VSDD seq. 1741; Segurança seq. 1755)

Base = `rust-backend-migration.md` rev. 18; matriz = `rust-migration-closure.md` rev. 4.

| Achado | Correção |
| --- | --- |
| VSDD V1 = Seg. 1 (escrita no `-wal` passa) | Base §A0, item 6: texto substituto da VSDD, **literal**. Matriz §3.1: ponto `catalog_before_exclusive` (lista da Segurança, literal); AC-4: `a0_wal_append_between_token_and_exclusive_aborts` e `a0_rollback_write_between_token_and_exclusive_aborts` |
| VSDD V2 = Seg. 2 e 6 (E0 impossível; `$T` em `tmpfs`) | Matriz E0: texto da Segurança, **literal**, mais uma frase da VSDD (`--manifest-path`). Comando de widget (§8) e baseline (§7.1) com `$T` em `/var/tmp`. Ver "Conflitos" |
| Seg. 3 (dois testes da AC-4 não podem passar) | Matriz AC-4 e §3.1: os nomes e a frase da Segurança, **literais** |
| Seg. 4 (recuperação após queda falsa) | Base §A0, item 4: texto da Segurança, **literal**; AC-4 com os três testes de queda |
| Seg. 5 (`--schema` ainda contorna) | Base §A0, item 9: texto da Segurança, **literal**; AC-13 com os dois testes |
| Seg. 7 (D15 incompleta: gravações automáticas) | Base §A0, item 11, e efeito (l); matriz AC-1: textos da Segurança, **literais** |
| VSDD V3 (+ Seg.) | Base §A0, item 4: texto da VSDD com o acréscimo da Segurança; AC-4 |
| VSDD V4 (+ Seg.) | Base §A0, item 5: redação da Segurança (mais conservadora); AC-3 com `a0_inspect_zeroed_journal_header_not_pending`. Ver "Conflitos" |
| VSDD V5 (+ Seg.) | §9, D15: o custo da opção (b) para automações e a identidade que muda a cada gravação |

**Conflitos entre os revisores (aplicada a leitura mais protetora aos acervos):**
- **V2, matriz linha 16 (E0).** A VSDD propôs "todo arquivo que o teste cria ou abre usa caminho absoluto dentro de `$T` (conferido pela guarda de AC-6)". A Segurança apontou que os testes leem arquivos do repositório e que a AC-6 não tem essa guarda, e propôs outro texto, com `$T` fora de `tmpfs`. Apliquei o da Segurança literalmente e acrescentei, à parte, a frase da VSDD sobre `--manifest-path`. **O texto da VSDD para V2 deixou de ser literal.** O da Segurança é mais protetor: exige disco não volátil, coerente com a recusa de `tmpfs` para backup, e restringe a escrita a `$T` sem prometer uma guarda inexistente.
- **V4, base §A0 item 5 (diário pendente).** A VSDD: "não vazio **e** com cabeçalho válido". A Segurança: "não vazio, salvo quando os primeiros 28 bytes são todos zero". A da Segurança trata como pendente qualquer cabeçalho não zerado, inclusive inválido, e recusa mais. Apliquei a da Segurança. **O texto da VSDD para V4 deixou de ser literal.**
- V1, Seg. 3, Seg. 4, Seg. 5 e Seg. 7 não conflitam e foram aplicados literalmente. V3 é o texto da VSDD mais o acréscimo da Segurança.

**Autodesafio desta revisão (não vale como revisão independente):**
- (a) A janela entre medir o token e tomar o modo exclusivo agora é coberta também no `-wal` (V1). Testado em banco sintético: escrita de outro processo detectada; sem `-wal` antes, o `-wal` de tamanho 0 criado pela abertura não dá alarme. A regra também aborta quando outra conexão, ao fechar, consolida o `-wal` no banco: é escrita real de outro processo, e abortar é o lado seguro.
- (b) A recuperação após queda com `-journal` pendente fica manual, sem o MAI tocar no banco interrompido: protege o acervo, mas pede ação do usuário.

## 11. Não verificado

- GTK4: nenhum build; DnD no Wayland, Broadway, AT-SPI, portais e `PR_SET_DUMPABLE` (U0).
- Conteúdo dos dois bancos: só `ls` e `stat`, sem abrir (regra do usuário).
- O comando de teste de widget e o método de desempenho ainda não foram executados.
- Tamanho real da extração para `mai-app`: estimado por contagem de linhas.
- Baseline Python: nenhum teste executado na cópia congelada.
- Leitor de EPUB: se o Qt de hoje mostra as imagens internas não foi conferido em execução (só por leitura do código).
- Os cenários de inspeção (escritor ativo, WAL reiniciado, banco aberto no processo) vêm do teste da Segurança com o SQLite do Python, não com o embutido no Rust.
- `unshare --net`, `ip link set lo up` sem privilégio e a cópia do `.venv` não foram testados aqui.
- O fluxo em modo exclusivo (escritor externo recusado antes e depois da troca para WAL; leitor WAL aberto recusa o exclusivo) foi executado só com o SQLite 3.51.2 do Python, num banco sintético em `/tmp`; não com o SQLite embutido no Rust.
- O fluxo em modo exclusivo, a recusa de `tmpfs` e a comparação do `-wal` foram testados só com o SQLite do Python (pela Architect) e com o SQLite 3.46.0 embutido do Rust em cópia temporária (pela Segurança, seq. 1755); não há código da A0 para testar.
