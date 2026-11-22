# Especificação VSDD — Migração Completa do Backend MAI para Rust

- **Componente/mudança:** Migração integral do backend `src/mai/` para Workspace Cargo em Rust (`mai-core`, `mai-db`, `mai-extract`, `mai-providers`, `mai-runtime`, `mai-api`, `mai-cli`) e desacoplamento completo da UI `src/mai_qt/` para consumo exclusivo via HTTP/WebSocket.
- **Responsável pela especificação:** VSDD Architect (revisão 8 — ajuste cirúrgico em `4b` exigindo `staging_tmp_path`, `staging_tmp_dev` e `staging_tmp_ino` não nulos e idênticos antes de `unlinkat` na recuperação).
- **Estado da especificação:** `em_revisao` (Fatia 1, Fatia 2 e modelos F1 `Organizer.tla` rev. 2 / `TaskQueue.tla` aprovados pelo `VSDD Reviewer`, e `4a`/`G1` encerrados na rev. 7; revisão 8 submetida para fechamento final de `4b` pelo `Security & Privacy Reviewer` antes de liberar a implementação da Fatia 3).
- **Linha de base do repositório:** commit `e95adcb`; suíte Python reportada em `67 passed` (`.venv/bin/pytest -q`); toolchain host verificada: `rustc 1.98.1`, `cargo 1.98.1`, `TLC 2.19` (`/home/marcusvinicus/.local/bin/tlc`); SQLite do `.venv` reportado em `3.51.2` (suporta `contentless_delete=1` no FTS5).
- **Fontes autoritativas de referência:**
  - Política VSDD: `~/.codex/instructions/vsdd.md`
  - Arquitetura padrão: `~/.codex/instructions/architecture.md`
  - Esquema SQLite atual: `db/schema.sql` e `src/mai/db/init.py`
  - Contratos HTTP/Schemas/CLI atuais: `src/mai/api/routes/*.py`, `src/mai/schemas/*.py`, `src/mai/core/config.py`, `pyproject.toml`
  - Regras de domínio atuais: `src/mai/ingest/pipeline.py`, `src/mai/ingest/extractors.py`, `src/mai/ingest/providers.py`, `src/mai/organizer/{namer,fs,service}.py`, `src/mai/review/service.py`, `src/mai/library/crud.py`, `src/mai/social/goodreads.py`, `src/mai/tasks/queue.py`
  - Acoplamento UI atual: `src/mai_qt/{services,backend_runner,app,theme}.py` e `src/mai_qt/widgets/settings_page.py`

---

## 1. Classificação VSDD e Profundidade Formal

### 1.1 Classificação de Risco: **Nível 2 (Crítico)**

Motivo explícito (conforme `vsdd.md`):
1. **Integridade de dados e sistema de arquivos do usuário:** `mai-db` lê e grava diretamente o banco `var/data/mai.db` existente e o índice `FTS5`; `mai-runtime` move, renomeia e apaga arquivos reais no disco (`apply_manifest`, `rollback_manifest`, `delete_disk=true`, `upload` cleanup). Erro de transição parcial ou colisão causa perda de arquivos ou corrupção lógica do catálogo.
2. **Segurança e fronteiras de entrada:** `POST /import/upload`, `POST /social/goodreads/import`, `POST /organize/preview`, `DELETE /books/*`, `GET /system/config` e `GET /opds/file/{file_id}` tratam nomes de arquivo não confiáveis, templates de caminho, caminhos no sistema de arquivos, exposição de configuração e autenticação em rede.
3. **Interfaces compartilhadas e contratos externos:** 13 grupos de rotas REST/WS/OPDS, 5 entrypoints CLI, variáveis `MAI_*` e novos endpoints que substituem acesso SQLAlchemy direto em `src/mai_qt/services.py`.

Exigência decorrente: **Revisão independente obrigatória** (VSDD Reviewer) desta spec antes de iniciar a implementação e inspeção independente dos candidatos entregues por fatia/fechamento, além de revisão pelo `Security & Privacy Reviewer` para superfície de rede, upload, contenção de caminhos e `delete_disk`.

### 1.2 Profundidade de Verificação (F0 / F1 / F2)

| Domínio / Propriedade | Profundidade | Justificativa e Ferramenta |
| --- | --- | --- |
| Regras puras (`mai-core`), compatibilidade `db/schema.sql` + `FTS5`, extração (`mai-extract`), providers (`mai-providers`), API REST/OPDS/WS (`mai-api`), CLI (`mai-cli`), desacoplamento `mai_qt` | **F0** | Lógica determinística de transformação, contratos JSON/XML/SQL e validação de entrada com testes unitários, golden corpora gerados do Python, `proptest` e bateria de contrato caixa-preta HTTP/WS. |
| Atomicidade do Organizer (`apply_manifest` / `rollback_manifest` + pausa/retomada do watcher + exclusividade com ingestão) | **F1** | Envolve múltiplas etapas no filesystem + DB + controle de concorrência com risco de perda/órfãos em crash no meio. Verificação formal em TLA+ com **TLC 2.19** (`VERIFIED_MODEL_BOUNDED` com limites declarados) + harness determinístico de injeção de falhas em Rust (`model_code_correspondence`), executados **no início da Fatia 3 (antes da implementação de `mai-runtime`)**. |
| Máquina de estados da `TaskQueue` persistida, lock de instância e recuperação no boot (`running -> pending` com `attempts`) | **F1** | Envolve concorrência de workers, reinício após crash (`SIGTERM`/`SIGKILL`), lock multi-processo e liveness sob limite de retentativas. Verificação formal em TLA+ com **TLC 2.19** (`VERIFIED_MODEL_BOUNDED`) + teste de integração com reinício e falha simulada, executados **no início da Fatia 3 (antes da implementação de `mai-runtime`)**. |
| Contenção de caminhos e atomicidade de Upload (`POST /import/upload`, `render_destination`, `delete_disk`) | **F0 + Testes Adversariais Determinísticos** | Sem concorrência distribuída complexa: contenção de path traversal/symlinks e rollback de upload são propriedades verificáveis exaustivamente por casos negativos (`O_NOFOLLOW`, `..`, nul-bytes, nomes absolutos) e injeção de falha transacional. |
| Análise formal de código (F2 — Kani/Lean) | **Dispensa justificada** | O custo de prova F2 sobre I/O de filesystem/SQLite/rede não agrega ganho proporcional acima de F1 (TLC) + harness de correspondência e testes de contrato; os cálculos puros de `mai-core` têm cobertura exaustiva por `proptest` e golden vectors em F0. |

---

## 2. Specify — Arquitetura, Requisitos e Comportamentos Proibidos

### 2.1 Arquitetura Alvo: Functional Core, Ports & Adapters + Composition Root

Workspace Cargo localizado em `rust/Cargo.toml` com os seguintes crates em `rust/crates/`:

```mermaid
flowchart LR
  subgraph Borders["Adaptadores de Entrada"]
    API["mai-api (Axum HTTP/WS/OPDS)"]
    CLI["mai-cli (Binários / Multi-call)"]
    RT["mai-runtime (Tokio Watcher + TaskQueue + Organizer Runner)"]
  end

  subgraph Core["Núcleo Funcional Puro (sem I/O)"]
    CORE["mai-core (Domínio, ISBN, NFKD, Scoring/Reconcile, Namer, Goodreads, Traits de Porta)"]
  end

  subgraph Infra["Adaptadores de Saída"]
    DB["mai-db (rusqlite bundled + FTS5 contentless_delete=1 + WAL + Read Pool / Single-Writer)"]
    EXT["mai-extract (SHA-256, EPUB, MOBI/AZW, PDF + fallback pdftotext/OCR)"]
    PROV["mai-providers (reqwest rustls: OpenLibrary, GoogleBooks, BookBrainz)"]
    FS["mai-runtime / FS (safe_move sem overwrite, contenção O_NOFOLLOW)"]
  end

  QT["mai-qt (PySide6 UI)"] -->|HTTP + WebSocket| API
  CLI --> RT
  CLI --> DB
  API --> RT
  API --> DB
  API --> CORE
  RT --> CORE
  DB -.->|implementa traits| CORE
  EXT -.->|implementa traits| CORE
  PROV -.->|implementa traits| CORE
  FS -.->|implementa traits| CORE
```

Regras estruturais obrigatórias (invariante arquitetural):
- **`mai-core`:** zero dependências de I/O (`std::fs`, `std::net`, `std::env`, `SystemTime::now()`, SQLite, HTTP ou Tokio). Tempo atual, configurações e semente/gerador chegam por parâmetro. Define os tipos de domínio e as *traits* de porta apenas nas fronteiras externas reais: `BookRepository`, `SearchIndex`, `MetadataProvider`, `FileExtractor`, `FileSystem`, `FileWatcher`, `TaskStore`.
- **Direção de dependências:** adaptadores (`mai-db`, `mai-extract`, `mai-providers`, `mai-runtime`, `mai-api`) dependem de `mai-core`; `mai-core` nunca depende de adaptadores.
- **Adaptadores finos:** parsing HTTP, mapeamento SQL e chamadas externas ficam nos adaptadores; regras de scoring, reconciliação, normalização, gramática de templates, e parsing/reconciliação Goodreads ficam exclusivamente em `mai-core`.
- **`mai-cli` (Composition Root):** único local que lê `Config` (`MAI_*` + `.env`), inicializa logging JSON estruturado, instancia pool de leitura + escritor único do `mai-db`, registra providers, sobe `TaskQueue` (com `flock` de instância) + `FileWatcher` e conecta `mai-api` ou subcomandos CLI.

### 2.2 Requisitos Verificáveis (`REQ1..REQ16`)

#### Núcleo Funcional (`mai-core`)

- **REQ1 — Normalização NFKD e ISBN-10/13:**
  - `normalize(text)`: executa decomposição NFKD, remove marcas combinantes (`UnicodeCategory::Mark`), preserva apenas caracteres alfanuméricos ou espaços (`is_alphanumeric() || is_whitespace()`), converte para lowercase e colapsa espaços em um único `' '`.
  - `isbn13(raw)`: extrai exclusivamente dígitos ASCII (`ch.is_ascii_digit()`) e `'X' | 'x'` (rejeitando dígitos Unicode não-ASCII como fullwidth):
    - Se 10 caracteres: aceita apenas quando os 9 primeiros são dígitos ASCII (`'0'..='9'`), o 10º é `'0'..='9' | 'X' | 'x'`, **e o dígito verificador ISBN-10 (módulo 11, pesos 10..1) é válido**. Converte para ISBN-13 com prefixo `"978"` + 9 primeiros dígitos + novo dígito verificador módulo 10 (`None` se inválido, nunca `panic!`).
    - Se 13 caracteres: retorna `Some(digits)` somente se todos forem dígitos ASCII e `validate_isbn13` (módulo 10, pesos alternados 1 e 3) passar.
  - **Mudança deliberada de contrato registrada:** o Python (`pipeline.py:590-608`) não validava o dígito verificador do ISBN-10 e aceitava `str.isdigit()` Unicode. Em Rust, exigir checksum ISBN-10 válido e dígitos estritamente ASCII é um endurecimento intencional de integridade (os testes existentes em `tests/test_goodreads_sync.py` usam `"0441569595"`, ISBN-10 válido).
  - **Vetores de referência:**
    - `"0441569595"` -> `Some("9780441569595")`
    - `"123456789X"` (soma `1*10+2*9+3*8+4*7+5*6+6*5+7*4+8*3+9*2+10*10 = 220 ≡ 0 mod 11`) -> `Some("9781234567897")`
    - `"978-0-306-40615-7"` -> `Some("9780306406157")`
    - `""`, `"   "`, `"9780000000000"`, `"1234567890"` (checksum ISBN-10 inválido: soma 210 mod 11 = 1), `"12X4567890"` (`X` fora da 10ª posição), `"９７８０３０６４０６１５７"` (não-ASCII) -> `None`.

- **REQ2 — Scoring e Reconciliação de Candidatos:**
  - `score_candidate(local, candidate)`:
    - Seleciona o **primeiro** ISBN-13 válido em `local.identifiers` (`next(isbn13(i) for i in local.identifiers if isbn13(i))`). Se esse ISBN existir e for igual a `candidate.ids["ISBN13"]`, retorna exatamente `score=1.0, title_sim=1.0, author_sim=1.0`.
    - Caso contrário:
      - `title_sim = wratio(normalize(local.title), normalize(candidate.title))` em `[0.0, 1.0]`, contribuindo `+0.35 * title_sim`.
      - `author_sim = token_sort_ratio(local.authors.join(" "), candidate.authors.join(" "))` em `[0.0, 1.0]`, contribuindo `+0.35 * author_sim`. **Importante:** conforme `pipeline.py:566`, `author_sim` compara as strings de autores *sem* `normalize()` e *case-sensitive* (ex.: `token_sort_ratio("Machado de Assis", "machado de assis") == 0.6875`).
      - Se ambos têm `year` e `|local.year - candidate.year| <= 1`: `+0.10`.
      - Se ambos têm `language` e `normalize(local.lang) == normalize(candidate.lang)`: `+0.05`.
      - Se `candidate.publisher` não é vazio: `+0.05`.
  - **Implementação dos algoritmos `WRatio` e `token_sort_ratio`:** como a crate `rapidfuzz` `0.5.0` implementa apenas `fuzz::ratio`, `mai-core` deve implementar um **port fiel** de `WRatio`, `token_sort_ratio` e `partial_ratio` equivalentes ao `rapidfuzz 3.14.6` do Python (sem pré-processamento implícito / sem `default_process`), calibrado contra um **corpus golden** de `>= 100` pares gerados a partir do `.venv` Python (cobrindo fronteiras `0.65`, `0.84`, `0.85`, `0.95`, diferença de maiúsculas/minúsculas, pontuação e reordenação de palavras) com erro máximo `|score_rust - score_py| <= 1e-4`.
  - `reconcile(scored)`: usa **ordenação estável** decrescente por `score` (preservando a ordem original em caso de empate, idêntico a `sorted(..., reverse=True)` do Python, garantindo paridade de `candidates_json` e `match_event.candidate_rank`).
    - Aceita automaticamente (`chosen = Some(top)`) se `top.score >= 0.85` **OU** (`top.title_sim >= 0.95 && top.author_sim >= 0.95` e (`len < 2` ou `top.score - second.score >= 0.05`)).
    - Caso contrário, `chosen = None`; se `0.65 <= top.score < 0.85` (intervalo **`[0.65, 0.85)`**, fechando a lacuna `(0.84, 0.85)` existente no Python), o item entra na fila de revisão (`auto_accepted = false`). Em `GET /review-pending`, `min_score` default é `0.65` e `max_score` default passa a `0.85` com comparação `< max_score` quando não informado (ou `<= max_score` quando `max_score` for passado explicitamente).

- **REQ3 — Namer e Templates do Organizador (`slugify`, `build_context`, `render_destination`):**
  - **Gramática fechada do template:** aceita apenas texto literal (sem `{` nem `}` isolados) intercalado por placeholders `{chave}` onde `chave` pertence ao conjunto `{title, author, author_last, year, isbn13, format, ext, series, series_index}`. Template vazio usa `{author_last}/{title}.{ext}`.
  - **Entradas inválidas no template (endurecimento deliberado de contrato — P1):** format specifiers (`{title:.10}`), conversões (`{title!r}`), chaves posicionais (`{0}`), **chaves desconhecidas** (no Python `SafeDict` retornava `""`), **escapes `{{`/`}}`** (no Python viravam `{`/`}` literais) ou chaves não pareadas `{`/`}` retornam `TemplateError` explícito (nunca `panic!`), marcando a operação no `preview_manifest` como `skipped` com motivo descritivo.
  - `slugify(value)`: NFKD -> ASCII ignorando não-ASCII -> remove `[<>:\|?*]` -> troca `/` e `\` por `-` -> colapsa `[\s_]+` em `_` -> remove `.` e `_` das extremidades -> fallback `"sem_nome"`.
  - **Regra única para `.` / `..` entre metadados e template (P1):** valores vindos de metadados (ex.: `title = ".."`) são passados por `slugify` e produzem `"sem_nome"` **sem** erro; o que retorna `TemplateError` são apenas templates que comecem por `/` (caminho absoluto) ou possuam segmentos literais `.` ou `..` estruturais no próprio template (ex.: `"../{title}"` ou `"./{title}"`).
  - **Paridade de `series`/`series_index` e limite POSIX (`NAME_MAX`):** `build_context` mantém `series = ""` e `series_index = ""` por padrão (paridade com `namer.py:46-47`). Cada segmento sanitizado é truncado a no máximo **`255` bytes UTF-8**, preservando a extensão (`.ext`) no último segmento quando presente.
  - **Vetores de referência:**
    - `slugify("José Saramago")` -> `"Jose_Saramago"`
    - `slugify("C++ / C#")` -> `"C++_-_C#"`
    - `slugify("..")` -> `"sem_nome"`
    - `render_destination("{author_last}/{title}.{ext}", {author_last: "Herbert", title: "..", ext: "epub"})` -> `Ok("Herbert/sem_nome.epub")`
    - `render_destination("{author_last}/{title}.{ext}", {author_last: "Herbert", title: "Dune: Messiah", ext: "epub"})` -> `Ok("Herbert/Dune_Messiah.epub")`
    - `render_destination("../{title}", ...)` / `render_destination("{unknown}", ...)` / `render_destination("{{ok}}", ...)` -> `Err(TemplateError)`

- **REQ4 — Parser e Reconciliador Goodreads CSV (lógica pura + aplicação):**
  - Suporta BOM UTF-8 (`\u{feff}`), aliases case-insensitive de cabeçalhos (`_HEADER_ALIASES` de `src/mai/social/goodreads.py`) e parsing de autores adicionais separados por `,`, `;`, `&` ou ` and `.
  - Ordem de match por linha: `GOODREADS` identifier -> `ISBN13/ISBN10/ISBN` -> `(normalize(title), casefold(primary_author))` -> `Work.sort_title` único.
  - Respeita integralmente as 10 opções de `GoodreadsSyncOptions` (`create_missing`, `apply_read_status`, `force_read_status`, `apply_rating`, `overwrite_rating`, `apply_tags`, `include_bookshelves`, `tag_prefix`, `apply_identifiers`, `dry_run`).
  - **Comportamento em `dry_run=true`:** contabiliza `GoodreadsSyncResult` completo sem efetivar escrita persistente no SQLite.
  - **Inválidas:** CSV sem cabeçalhos ou UTF-8 inválido retorna erro explícito (`400` na API / exit != 0 na CLI).

#### Persistência e Busca (`mai-db`)

- **REQ5 — Compatibilidade com `db/schema.sql`, FTS5 `contentless_delete=1` e Proteção do Banco Real:**
  - Compila SQLite via `rusqlite` com feature `bundled` (versão moderna com suporte nativo a FTS5 `contentless_delete=1` e tokenizador `unicode61 remove_diacritics 2`).
  - **Correção estrutural do FTS5 e convivência Python+Rust na Fatia 1 (Bloqueio A — opção (a)):** em SQLite, `content=''` sem `contentless_delete=1` não apaga termos antigos ao executar `INSERT INTO search(search, rowid, ...) VALUES('delete', old_id, NULL, ...)`. Para garantir compatibilidade mútua entre `mai-db` e o código Python nas Fatias 1–3:
    - **Atualização conjunta na Fatia 1:** atualizar `db/schema.sql`, `src/mai/db/init.py` e `src/mai/db/indexer.py` (além de `mai-db`) mantendo exatamente os nomes dos triggers `trg_search_insert`, `trg_search_update` e `trg_search_delete`.
    - O DDL em `db/schema.sql` passa a `CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(title, authors, series, publisher, tags, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');`.
    - `trg_search_update` usa `DELETE FROM search WHERE rowid = OLD.id;` seguido de `INSERT INTO search(rowid, title, authors, series, publisher, tags) SELECT NEW.id, title, authors, series, publisher, tags FROM vw_edition_search WHERE edition_id = NEW.id;`.
    - `trg_search_delete` usa `DELETE FROM search WHERE rowid = OLD.id;`.
    - `DELETE_SQL` em `src/mai/db/indexer.py` passa a `DELETE FROM search WHERE rowid = :edition_id`, e a suíte `.venv/bin/pytest -q` deve permanecer 100% verde após essa atualização na Fatia 1.
    - Tanto `mai-db` quanto `apply_schema` em `src/mai/db/init.py` detectam de forma idempotente se um banco pré-existente possui `search` sem `contentless_delete=1` em `sqlite_master` e, após o backup verificado abaixo, executam em transação o drop dos triggers/tabela `search` legados, recriação com `contentless_delete=1` + triggers corrigidos e rebuild completo a partir de `vw_edition_search`.
  - **Proteção e método de backup online seguro (Bloqueio B):**
    - Proibido qualquer teste automatizado (Rust ou Python) tocar `var/data/mai.db` — testes operam apenas sobre cópias temporárias ou fixtures em `TempDir`.
    - Antes de alterar `journal_mode` para `WAL` ou migrar/reconstruir um banco pré-existente não-vazio, `mai-db` (e `apply_schema` Python ao detectar migração FTS) cria backup usando obrigatoriamente a **API de backup online do SQLite** (`rusqlite::backup::Backup` em Rust; `sqlite3.Connection.backup` em Python) para `<db_path>.bak.<YYYYMMDDTHHMMSSZ>`, segura mesmo sob WAL e acessos concorrentes.
    - Imediatamente após o backup, executar `PRAGMA integrity_check;` sobre o arquivo `<db_path>.bak.<YYYYMMDDTHHMMSSZ>`, exigindo retorno `"ok"`. Se a criação do backup ou o `PRAGMA integrity_check` falhar, **abortar** a migração sem alterar o banco original.
  - Mantém aplicação idempotente de `db/schema.sql` e colunas aditivas idempotentes (`_ensure_edition_columns` para `edition.rating`/`read_status`, `attempts` em `task` conforme `REQ10`, e `displaced_file_id`/`displaced_keep_path`/`staging_tmp_path`/`staging_tmp_dev`/`staging_tmp_ino` em `organize_op` conforme `REQ11`).
  - Configura por conexão: `PRAGMA foreign_keys = ON;`, `PRAGMA busy_timeout = 5000;`; na inicialização de escrita: `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`.

- **REQ6 — Concorrência, Indexador FTS5 sem Termos Fantasmas e Sem N+1:**
  - Todas as escritas intra-processo passam por escritor serializado em transações `BEGIN IMMEDIATE`; leituras concorrentes usam pool read-only (`SQLITE_OPEN_READ_ONLY` após inicialização do schema).
  - **Coexistência restrita entre processos (Fatias 1–3 — P4):** enquanto `mai-qt`/SQLAlchemy Python e binários Rust puderem acessar o mesmo banco em processos distintos, a convivência fica limitada a **leitura e CRUD síncrono** (ou bancos de teste isolados); é **proibido** executar workers em background Python (`mai-api` Python, `mai-import --watch`, `mai-organize` Python) simultaneamente a workers Rust no mesmo banco. `mai-db` usa `busy_timeout = 5000` + retry limitado com backoff exponencial (até 5 tentativas dentro de 5 s) em `SQLITE_BUSY`/`SQLITE_LOCKED` (meta: nenhuma perda de transação nem erro visível ao usuário dentro do retry budget de 5 s).
  - **Indexador FTS5 (`FtsIndexer::upsert_for_edition`):** sempre executa `DELETE FROM search WHERE rowid = ?1` seguido de `INSERT INTO search(rowid, title, authors, series, publisher, tags) ...` dentro da mesma transação de escrita para qualquer mutação em `work`, `edition`, `work_author`, `book_tag` ou `series_entry`.
  - **Consultas com `MATCH`:** toda busca FTS5 usa `SELECT DISTINCT` ao fazer JOIN com tabelas 1:N (`work_author`, `book_tag`, `series_entry`).
  - Listagens (`GET /books`, `GET /books/{id}`, `GET /review-pending`, `GET /stats`, `GET /collections`, `GET /opds/catalog`) devem usar consultas em lote (`WHERE ... IN (...)` ou agregações SQL), proibindo queries N+1 por edição.
  - **Unicidade de coleções raiz:** como `UNIQUE(parent_id, name)` no SQLite permite múltiplos `NULL`, `mai-db` valida explicitamente duplicidade quando `parent_id IS NULL` antes de inserir/renomear, retornando conflito (`409`).
  - **Compatibilidade de timestamps:** leitura tolerante para timestamps legados SQLite (`YYYY-MM-DD HH:MM:SS` e ISO-8601 com/sem fração/TZ).

#### Extração e Provedores (`mai-extract` & `mai-providers`)

- **REQ7 — Hashing e Extração Local de Ebooks:**
  - `compute_sha256` em streaming com buffer fixo (1 MiB), sem carregar arquivo inteiro na RAM.
  - Extensões suportadas: `.epub`, `.pdf`, `.mobi`, `.azw`, `.azw3` (case-insensitive).
  - **EPUB:** `zip` + `quick-xml` lendo `META-INF/container.xml` -> `content.opf` (Dublin Core `title`, `creator`, `language`, `identifier`) e contagem de caracteres alfanuméricos do spine para estimativa de páginas (`round(chars / MAI_EBOOK_CHARS_PER_PAGE)`).
  - **MOBI/AZW/AZW3:** parser em Rust puro para headers PDB/PalmDOC/EXTH (`Title`, `Author`, `ASIN`/ISBN). Arquivos protegidos por DRM são marcados com `drm=true` / erro explícito sem tentativa de remoção ou contorno.
  - **PDF:** extração em Rust puro (`lopdf`/`pdf-extract`) para `Info`/XMP, páginas, texto das 3 primeiras páginas e heurísticas `_choose_pdf_title` / `_choose_pdf_authors` / `_infer_pdf_title_and_authors` (rejeitando títulos suspeitos `.qxd/.docx` etc. conforme `extractors.py`). Se o parser Rust puro retornar texto vazio/ilegível e `pdftotext` existir no `PATH`, usar fallback via subprocesso time-bounded; se `MAI_PDF_OCR_ENABLED=true` e caracteres alfanuméricos extraídos < `MAI_PDF_OCR_TRIGGER_TEXT_CHARS`, rasterizar até `MAI_PDF_OCR_MAX_PAGES` páginas com `pdftoppm` (`MAI_PDF_OCR_DPI`) e executar `tesseract` (`MAI_PDF_OCR_LANG`, `--psm 6`, timeout `MAI_PDF_OCR_TIMEOUT_SECONDS`).
  - **Baseline de referência para Fatia 2:** gerar e versionar snapshots de metadados extraídos pelo PyMuPDF atual sobre `beta_pack/` (12 arquivos `.epub`/`.pdf`) antes de validar paridade de `mai-extract`.
  - **Proibido:** remover ou contornar DRM; vazar arquivos temporários de OCR em caso de erro ou timeout.

- **REQ8 — Provedores HTTP Externos (`mai-providers`):**
  - Clientes assíncronos `reqwest` (TLS `rustls`) para Open Library (`/search.json` e `/works/{olid}/ratings.json`), Google Books (`/books/v1/volumes`, com `key` opcional via `MAI_GOOGLE_BOOKS_KEY`) e BookBrainz (`/ws/1/search/edition`).
  - **Melhoria explícita de contrato:** no Python atual (`providers.py:429,506,595`), busca e lookup usam `15s` fixo e não há retry automático. Em Rust, todas as requisições de provedores passam a respeitar `MAI_PROVIDER_TIMEOUT` (default `15.0s`; ratings `min(timeout, 8.0s)`) e aplicam retry com backoff exponencial limitado (até 2 retentativas com jitter) exclusivamente para HTTP `429` e `5xx`/erros transitórios de rede.
  - Falha de um provedor nunca trava o executor `tokio` nem aborta a ingestão (falha parcial é registrada e pipeline prossegue com metadados locais/outros provedores).
  - Extração de IDs (`ISBN13`, `ISBN10`, `OLID`, `OLWORK`, `GBID`, `BBID`, `LIBRARYTHING`, `OCLC`, `LCCN`, `DOI`, `MBID`), séries, categorias e ratings externos com paridade ao `src/mai/ingest/providers.py`.
  - **Override para testes caixa-preta:** aceita `MAI_OPENLIBRARY_BASE_URL`, `MAI_GOOGLE_BOOKS_BASE_URL` e `MAI_BOOKBRAINZ_BASE_URL` (apenas quando configurados em ambiente de teste).

#### Runtime, Concorrência, Watcher e Organizador (`mai-runtime`)

- **REQ9 — Runtime Assíncrono Sem Bloqueio e Watcher:**
  - Proibido executar I/O síncrono de `rusqlite`, `std::fs` ou `std::process::Command` diretamente no executor Tokio de requisições HTTP; usar `tokio::task::spawn_blocking` ou atores dedicados + canais assíncronos.
  - `FileWatcher` via `notify`: observa recursivamente os diretórios configurados; reage a eventos `Create` e `Modify(Data)` estabilizados por debounce configurável (300–500 ms), filtrando extensões em `SUPPORTED_EXTENSIONS` e ignorando arquivos temporários internos (`.mai.tmp.*`, `.mai.keep.*`). Respeita `MAI_DISABLE_WATCHER=1` e `DISABLE_WATCHER=1`.

- **REQ10 — Fila Persistida (`TaskQueue`), Dono Único e Recuperação no Boot (Alvo F1):**
  - Persiste tarefas na tabela `task` com `kind` em `{"import_scan", "organize_apply", "organize_rollback"}` e `status` em `{"pending", "running", "done", "failed"}`.
  - **Coluna aditiva idempotente de tentativas:** na inicialização do `mai-db`, garantir via `PRAGMA table_info(task)` + `ALTER TABLE task ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0` (mesmo padrão aditivo de `_ensure_edition_columns`), preservando compatibilidade com `db/schema.sql`.
  - **Lock de instância (`flock` e proibição de workers Python simultâneos — P4):** ao iniciar workers da `TaskQueue`, adquirir `flock` exclusivo não-bloqueante em `<db_dir>/.mai-worker.lock`. Apenas o processo detentor do lock executa recuperação de boot e processa a fila; processos secundários Rust operam apenas como produtores (`enqueue`) ou retornam erro claro ao tentar subir workers duplicados. É proibido executar workers Python (`mai-api` Python / `mai-import --watch` / `mai-organize` Python) simultaneamente a workers Rust no mesmo banco.
  - **Recuperação no boot (`BootRecover`):** antes de iniciar os workers (`MAI_TASK_WORKERS`, default `1`), em transação `BEGIN IMMEDIATE`:
    - Tarefas com `status = 'running'` e `attempts < MAI_TASK_MAX_ATTEMPTS` (default `3`) retornam para `status = 'pending'`, `attempts = attempts + 1`, `started_at = NULL`, `finished_at = NULL`, `result_json = NULL`.
    - Tarefas com `status = 'running'` e `attempts >= MAI_TASK_MAX_ATTEMPTS` passam definitivamente para `status = 'failed'`, `finished_at = CURRENT_TIMESTAMP`, `result_json = '{"error":"max_attempts_exceeded"}'`.
    - Tarefas `pending` são carregadas em ordem `id ASC`.
  - **Reivindicação atômica condicional:** workers reivindicam tarefa exclusivamente com `UPDATE task SET status = 'running', started_at = ? WHERE id = ? AND status = 'pending' RETURNING ...`; se `0` linhas afetadas, ignoram sem executar duas vezes.
  - **Canal `/ws/status` (e fronteira pré-upgrade):** valida autenticação (Bearer administrativo em bind não-loopback ou quando `MAI_REQUIRE_AUTH_LOOPBACK=1`) **e** cabeçalhos `Host` + `Origin` **antes** do upgrade WebSocket (`101 Switching Protocols`) e antes de emitir qualquer evento; rejeita (`400`/`401`/`403`) qualquer token/credencial em query string (`?token=...`) e origens cross-site fora de `MAI_CORS_ORIGINS`. Limita conexões simultâneas (`MAI_WS_MAX_CONNECTIONS`, default `32`) e aplica timeout/descarte a consumidores lentos. Mantém payload JSON compatível `{ "watcher": "running"|"stopped", "queue": <pending>, "running": <running>, "last_ingest": <iso|null> }` com heartbeat de 2 s e envio imediato em mudança de estado.
  - **Erros sanitizados em `task.result_json`:** falhas de execução em background gravam apenas código/categoria sanitizada (ex.: `{"error":"import_failed","code":"E_IO"}`) — **proibido** gravar `str(exc)` bruto, caminhos de filesystem do servidor ou detalhes SQL (corrige o vazamento presente em `src/mai/tasks/queue.py:390`).
  - **Shutdown (`SIGINT`/`SIGTERM`):** sinaliza parada aos workers, aguarda drenagem limitada e libera o `flock`.

- **REQ11 — Atomicidade, Reconciliação e Contenção Ancorada do Organizador (Alvo F1):**
  - **Exclusividade com ingestão:** `apply_manifest` e `rollback_manifest` adquirem lock exclusivo compartilhado com `import_scan`, `POST /import/upload` e o handler do `FileWatcher` (além de pausa do watcher via guard RAII/Drop que garante restauração no retorno normal ou em erro). Regra de restauração no `rollback`: restaura watcher se estava ativo antes do `rollback` **ou** se `manifest.watcher_state == "running"` salvo no `apply` (paridade com `organizer/service.py:227`).
  - **Fronteira de raízes autorizadas pelo operador (origem vs destino):**
    - Raízes autorizadas nunca são definidas pelo cliente nem confiadas cegamente de linhas antigas no DB. A configuração separa explicitamente **raízes de origem/inbox** (`MAI_WATCH_PATHS`, `MAI_UPLOAD_DIR`, `MAI_ALLOWED_SOURCE_ROOTS`) e **raízes de destino do organizador** (`MAI_ORGANIZER_ROOTS` / `MAI_LIBRARY_DIR`).
    - Em `POST /organize/preview`, `body.root` deve coincidir ou estar estritamente contido em uma raiz de destino autorizada pelo operador (caso contrário, retorna `403 Forbidden`, sem criar diretórios arbitrários).
    - Em `apply_manifest`, `rollback_manifest` **e** na reconciliação de boot (`BootReconcileApply` / `BootReconcileRollback`), `manifest.root`, `op.src_path`, `op.dst_path` e `op.displaced_keep_path` são revalidados contra as raízes autorizadas atuais (origem em `src_path`, destino em `manifest.root`/`dst_path`/`displaced_keep_path`).
  - **Detecção de colisão já no `preview_manifest`:** rastrear `dst_path` já planejados no mesmo manifesto; se uma 2ª+ operação resultar no mesmo `dst_path`, marcá-la `skipped` com `reason = "duplicate_destination_in_manifest"`.
  - **Estado transitório `moving`, deslocamento em 2 passos separados (`R2`) e `rolling_back` (P3):**
    - `organize_manifest.status` admite `{"preview", "applying", "applied", "failed", "rolling_back", "rolled_back"}`.
    - `organize_op.status` admite `{"planned", "skipped", "moving", "done", "rolling_back", "failed", "reverted"}`.
    - Colunas aditivas idempotentes em `organize_op`: `displaced_file_id INTEGER`, `displaced_keep_path TEXT`, `staging_tmp_path TEXT`, `staging_tmp_dev INTEGER` e `staging_tmp_ino INTEGER`.
    - Sequência separada FS vs SQLite (espelhada no modelo F1 `Organizer.tla` revisão 2):
      1. `MarkMoving`: transação DB grava `op.status = 'moving'` (e `displaced_file_id`/`displaced_keep_path = "{dst}.mai.keep.{op.id}"` caso haja colisão em `dst` com hash distinto).
      2. `DisplaceDstToKeepFs`: operação apenas FS move `dst` para `.mai.keep.{op.id}` via `renameat2(RENAME_NOREPLACE)` ancorado (sem atualizar o DB no mesmo passo).
      3. `CommitDisplacedDb`: transação SQLite `BEGIN IMMEDIATE` separada atualiza `file.path = displaced_keep_path` do arquivo deslocado (um crash entre o passo 2 e o passo 3 é recuperado idempotente e seguramente por `BootReconcileApply`).
  - **Reconciliação idempotente no boot / reexecução (`apply` ou `rollback` — P3 / R2) e limpeza verificável de temporários:** para toda op em `moving` ou `rolling_back` (após revalidar raízes autorizadas e fronteira de escritores):
    0. Permitir `unlinkat(dst_dir_fd, tmp_name, 0)` **somente** quando os **três** campos da operação recuperável (`op.status` em `'moving'`, `'rolling_back'` ou `'failed'`) estiverem todos preenchidos (**obrigatórios e não nulos:** `op.staging_tmp_path IS NOT NULL`, `op.staging_tmp_dev IS NOT NULL` e `op.staging_tmp_ino IS NOT NULL`) e houver correspondência **exata** entre registro e disco: (a) `op.staging_tmp_path` contido nas raízes autorizadas e correspondendo exatamente ao diretório pai ancorado e a `tmp_name`; e (b) `fstatat(dst_dir_fd, tmp_name, AT_SYMLINK_NOFOLLOW)` confirmando `S_ISREG` (não symlink/dir) com `(st_dev, st_ino)` exatos a `(op.staging_tmp_dev, op.staging_tmp_ino)` (limpando em seguida `staging_tmp_path = NULL`, `staging_tmp_dev = NULL`, `staging_tmp_ino = NULL`). Se **qualquer um** dos três campos (`staging_tmp_path`, `staging_tmp_dev`, `staging_tmp_ino`) for `NULL` (ex.: crash entre pré-registro de caminho e persistência da identidade após `O_CREAT | O_EXCL`) ou divergir do disco, o arquivo temporário deve ser **preservado intacto** (nunca apagado via `unlinkat`) e a operação limpa apenas a referência lógica (`staging_tmp_* = NULL`) conforme recuperação segura. **Proibido** apagar por padrão de nome (ex.: `*.mai.tmp.*`).
    1. Se `displaced_keep_path` estiver preenchido, existir no disco e o registro `displaced_file_id` ainda apontar para `dst`, commitar no DB `file.path = displaced_keep_path`.
    2. Se `src` estiver presente e `dst` já contiver o livro (`sha256(src) == sha256(dst) == op.src_sha256`, crash pós-EXDEV), confirmar `(st_dev, st_ino)` de `src` via `fstatat(..., AT_SYMLINK_NOFOLLOW)` e remover `src` via `unlinkat` ancorado (mantendo `op.status = 'moving'` caso haja crash imediato, convergindo para o passo 3).
    3. Se `src` ausente e `dst` existente com `sha256(dst) == op.src_sha256`: commitar `op.status = 'done'`, `file.path = dst`, `dst_sha256`, `staging_tmp_path = NULL`, `staging_tmp_dev = NULL`, `staging_tmp_ino = NULL`, FTS.
    4. Se `src` existente e `dst` ausente: reverter `op.status = 'planned'` (ou concluir `reverted` atualizando `file.path = src` e `displaced_file_id -> dst` na mesma transação se `rolling_back` e `.mai.keep` já restaurado). Caso `src` e `dst` coexistam com hashes divergentes -> `failed` (`"crash_conflict_both_present"`, preservando ambos); caso ambos ausentes -> `failed` (`"src_and_dst_missing_after_crash"`).
  - **Fronteira de escritores efetiva, preservação de identidade `(st_dev, st_ino)` e I/O ancorado sem TOCTOU/symlinks (`openat`/`openat2`):**
    - **Verificação estrita da fronteira de escritores (`verify_trusted_dir`):** exigida nos diretórios de mutação (`MAI_WATCH_PATHS`, `MAI_UPLOAD_DIR`, `MAI_LIBRARY_DIR`, `MAI_ORGANIZER_ROOTS`, `MAI_ALLOWED_SOURCE_ROOTS`) e em todos os componentes pais relevantes dentro das raízes:
      1. **Dono confiável:** `fstat(dir_fd).st_uid == geteuid()`;
      2. **Zero escrita para grupo e outros:** `(st_mode & 0o022) == 0` (rejeita `0770`, `0775`, `0777`, etc.);
      3. **Verificação de ACLs POSIX:** consulta xattrs `system.posix_acl_access` e `system.posix_acl_default` via `fgetxattr(dir_fd, ...)`, recusando a operação antes de mutar se qualquer entrada conceder escrita (`ACL_WRITE`) a usuário/grupo/outros além do `ACL_USER_OBJ` confiável (`st_uid`) ou se o backend de permissões/filesystem não puder comprovar ausência de escritores externos não autorizados.
      - *Modelo de ameaça explícito:* essa checagem impõe ausência de outros usuários/grupos escritores locais no host, combinada a `OperationLock`/`flock` para processos cooperantes do MAI e à rechecagem de `(st_dev, st_ino)`; ela **não** elimina competição externa fora do controle do MAI executando sob o **mesmo UID** (`geteuid()`).
    - Proibido usar `std::fs::canonicalize` seguido de `open`/`rename`/`unlink` baseados em string de caminho (elimina janela TOCTOU).
    - Toda operação de filesystem abre previamente o descritor da raiz autorizada pelo operador validado com `verify_trusted_dir` e executa **traversal ancorado componente a componente** sem seguir symlinks (`openat2(..., RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` no Linux ou laço `openat(..., O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` portátil, aplicando `verify_trusted_dir` em cada diretório pai percorrido), validando arquivo regular (`S_ISREG`) e capturando **`(st_dev, st_ino)`** via `fstat(fd)` antes de ler/hashear ou mutar.
    - `safe_move` ancorado com verificação de identidade:
      - Antes da movimentação, abre `src` via `openat2(src_dir_fd, src_name, RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | O_RDONLY | O_NOFOLLOW)`, valida `S_ISREG` e fixa `(src_dev, src_ino)`. Em todo ponto antes de `renameat2`/`unlinkat` no `src_dir_fd` (ou no `dst_dir_fd` após deslocar), confere via `fstatat(..., AT_SYMLINK_NOFOLLOW)` que `(st_dev, st_ino)` permanece inalterado; qualquer troca concorrente detectada aborta com erro seguro (`"unexpected_concurrent_inode_change"`).
      - Mesmo-FS: usa `renameat2(src_dir_fd, src_name, dst_dir_fd, dst_name, RENAME_NOREPLACE)`; quando `renameat2` não estiver disponível, usa fallback com `linkat` respeitando estritamente o contrato Linux (passar flags `0` em `linkat(src_dir_fd, src_name, dst_dir_fd, dst_name, 0)` — `linkat` no Linux não segue symlinks finais com flags `0` e **não aceita** `AT_SYMLINK_NOFOLLOW` — ou vincular por `/proc/self/fd/<fd>` com `AT_SYMLINK_FOLLOW` após `fstat` verificando `(st_dev, st_ino)`) seguido de rechecagem `fstatat(src_dir_fd, src_name, AT_SYMLINK_NOFOLLOW)` + `unlinkat(src_dir_fd, src_name, 0)`.
      - `EXDEV`: grava `staging_tmp_path = "{dst_parent}/.{dst_name}.mai.tmp.{manifest_id}.{op_id}.{uuid32hex}"` no DB **antes** de criar `.{dst_name}.mai.tmp.{manifest_id}.{op_id}.{uuid32hex}` com `openat(dst_dir_fd, tmp_name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW)`; imediatamente após criar/abrir o descritor temporário, executa `fstat(tmp_fd)` (confirmando `S_ISREG`) e **persiste `staging_tmp_dev` e `staging_tmp_ino` na linha `organize_op`** antes da cópia (um crash antes de persistir `staging_tmp_dev`/`staging_tmp_ino` preserva o arquivo físico intacto na recuperação do passo 0 acima, limpando apenas a referência lógica no DB). Copia lendo do **`fd` de origem já aberto e verificado**, executa `sync_all()`, valida SHA-256/tamanho e `(staging_tmp_dev, staging_tmp_ino)`, aplica `renameat2(RENAME_NOREPLACE)` para `dst`, confere `(src_dev, src_ino)` via `fstatat(src_dir_fd, src_name, AT_SYMLINK_NOFOLLOW)` e só então remove `src` via `unlinkat(src_dir_fd, src_name, 0)` (limpando `staging_tmp_* = NULL`).
    - No `rollback_manifest`: grava `op.status = 'rolling_back'` antes de mover; revalida raízes autorizadas, `verify_trusted_dir` (`st_uid == geteuid()`, `mode & 0o022 == 0`, POSIX ACLs), symlinks via `DirFd` e `(st_dev, st_ino)` na origem e destino; se `src_path` já existir, marca `failed` sem sobrescrever; após `MoveBackToSrc` (`dst -> src`) e `RestoreDisplacedFromKeep` (`.mai.keep.{op.id} -> dst` no mesmo `dst_dir_fd`), executa `CommitOpReverted` em **uma única transação SQLite** atualizando `file.path` da edição principal (`-> src`) e o de `displaced_file_id` (`-> dst`), respeitando `UNIQUE(file.path)`. Qualquer desvio de contenção, permissão/ACL insegura, symlink ou troca de inode marca a op como `failed` (`"path_traversal_or_symlink"` / `"untrusted_dir_permissions"` / `"unexpected_concurrent_inode_change"`).
  - **Proibido:** deletar arquivo físico do usuário durante `apply_manifest` ou `rollback_manifest`.

#### Segurança, API HTTP/WS/OPDS e CLI (`mai-api` & `mai-cli`)

- **REQ12 — Compatibilidade das 13 Rotas Existentes e Bateria de Contrato Caixa-Preta:**
  - Implementar com paridade de método, path, query params, status codes e payloads JSON/XML/HTML (com as quebras deliberadas `S1`/`O2` abaixo):
    1. `GET /health` (público em qualquer bind; retorna apenas `{ status, db }`, sem expor caminhos ou metadados)
    2. `POST /auth/login` (**S1 — quebra deliberada:** aceita **exclusivamente** a credencial administrativa `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` — nunca `MAI_OPDS_*`; compara usuário e senha via digest SHA-256 + `subtle::ConstantTimeEq` **sem curto-circuito**, respeita teto de tamanho e rate limiting, rejeita credencial padrão `"mai"`/vazia em não-loopback com falha uniforme `401`, e responde `Cache-Control: no-store` com token `MAI_API_TOKEN` ou segredo CSPRNG de 256 bits em RAM — **nunca** `"mai-local-token"` de `src/mai/api/routes/auth.py:26`)
    3. `GET /books` (estendido retrocompatível: filtros opcionais `collection_id`, `unfiled_only`, `read_status`, `format`; `limit` `1..=500`, default `25`), `GET /books/{edition_id}`, `PATCH /books/{edition_id}`, `DELETE /books/{edition_id}`
    4. `POST /import/scan` (`202` — `paths` do payload só podem selecionar subcaminhos estritamente dentro das raízes de origem autorizadas pelo operador; fora da raiz -> `403`), `POST /import/watch` (idem), `DELETE /import/watch`, `POST /import/upload` (`201`)
    5. `POST /organize/preview` (`root` do payload validado dentro das raízes de destino autorizadas -> `403` fora), `POST /organize/apply/{manifest_id}`, `POST /organize/rollback/{manifest_id}`, `GET /organize/{manifest_id}` (e alias `/organize/manifests*`, se exposto)
    6. `POST /providers/fetch`
    7. `POST /files/attach` (preserva estritamente a semântica Python de `src/mai/api/routes/files.py:61-67`: por `path`, apenas consulta/associa registros já indexados na tabela `file` do DB, sem abrir/ler arquivos arbitrários do disco fora das raízes autorizadas), `DELETE /files/{file_id}`
    8. `GET /review-pending`, `POST /review/resolve`
    9. `POST /social/goodreads/import` (aplica limite streaming de payload CSV `MAI_MAX_CSV_BYTES`, default `32 MiB`)
    10. `GET /tasks`, `GET /tasks/{task_id}`
    11. `WS /ws/status` (autenticação + `Host`/`Origin` validados **antes** do upgrade; sem `?token=...`)
    12. `GET /opds/catalog`, `GET /opds/file/{file_id}` (Basic Auth dedicada `MAI_OPDS_USERNAME`/`MAI_OPDS_PASSWORD` ou Bearer administrativo; `GET /opds/file/{id}` executa traversal ancorado em `DirFd` sem symlinks dentro de raiz autorizada validada com `verify_trusted_dir`, valida `fstat` `S_ISREG` e transmite diretamente do descritor aberto sem reabrir por caminho)
    13. `GET /dashboard/organize` + mounts condicionais `/static` e `/app` quando existirem (`X-Content-Type-Options: nosniff` e CSP restritiva).
  - **Atomicidade e contenção ancorada de `delete_disk=true` (`DELETE /books/{id}`, `DELETE /files/{id}`, `POST /books/bulk/delete`):**
    - Executar **commit da exclusão no banco primeiro**; só depois validar `DirFd` ancorado (raiz autorizada e diretórios pais validados com `verify_trusted_dir` — `st_uid == geteuid()`, `mode & 0o022 == 0` e POSIX ACLs seguras —, traversal `RESOLVE_NO_SYMLINKS`/`O_NOFOLLOW`, `fstatat(..., AT_SYMLINK_NOFOLLOW)` confirmando `S_ISREG` e identidade `(st_dev, st_ino)` consistente) antes de `unlinkat(parent_dir_fd, basename, 0)`, exclusivamente para caminhos contidos em `MAI_UPLOAD_DIR`, `MAI_WATCH_PATHS`, `MAI_LIBRARY_DIR` ou `MAI_ORGANIZER_ROOTS`.
    - `watch_paths` de requisição ou parâmetros de cliente nunca ampliam a fronteira de exclusão; **`MAI_ALLOW_UNRESTRICTED_DELETE_DISK` é estritamente proibido em todo o perfil de rede (`is_network_profile = !is_loopback_listener || MAI_BEHIND_TLS_PROXY=1`)**: é ignorado em runtime **e** recusa o boot fail-closed (`exit != 0`) se configurado nesse perfil (mesmo com upstream escutando em loopback atrás de proxy TLS). Em erro ou fora de raiz, registra entrada sanitizada em `disk_errors` (código de erro + `file_id`/`basename`, sem caminho absoluto em rede) sem reverter o DB.
  - **Bateria de contrato caixa-preta (substitui execução literal dos testes com monkeypatch Python):**
    - Suíte dedicada (`tests/contract/`) executando `httpx`/`websockets` contra subprocesso real `mai-api` Rust usando: (a) snapshots JSON/XML gravados do Python de referência; (b) `MAI_OPENLIBRARY_BASE_URL`, `MAI_GOOGLE_BOOKS_BASE_URL`, `MAI_BOOKBRAINZ_BASE_URL` apontando para mock HTTP local; (c) pontos de injeção de falha compilados **exclusivamente** atrás de `#[cfg(feature = "test-failpoints")]` (`MAI_TEST_FAILPOINT`, indisponíveis em binários release de produção).
    - Mapeamento dos testes atuais:
      - *Portados para caixa-preta HTTP/CLI:* `test_books_crud.py`, `test_import_upload.py` (usando mock HTTP via `MAI_*_BASE_URL` + EPUB/PDF reais + binário de teste com feature `test-failpoints`), `test_opds.py`, `test_goodreads_sync.py`, `test_review_service.py`, `test_services.py`.
      - *Portados para testes nativos Rust (`cargo test`):* `test_matching_auto_accept.py` -> `mai-core`; `test_author_identifiers.py` -> `mai-db`; `test_openlibrary_provider_ids.py` -> `mai-providers`; `test_pdf_extract_text_title_author.py`, `test_pdf_ingest_isbn.py`, `test_pdf_ingest_ocr_isbn.py` -> `mai-extract` + `mai-runtime`.
      - *Mantidos em Python (Fatia 4):* `test_qt_smoke.py`, `test_qt_flows.py`, `test_qt_redesign.py`, `test_packaging_runtime.py`.
      - *Descartados após retirada do backend Python:* testes acoplados exclusivamente a `TestClient(create_app())` + monkeypatch em `sqlalchemy.orm.Session`.

- **REQ13 — Segurança de Upload, Limites Streaming e Contenção Sem Symlinks:**
  - Sanitização de `filename` (paridade exata com `imports.py:38-44`): `Path::file_name()`, remove `\0`, substitui `[^A-Za-z0-9._-]+` por `_`, aplica `.trim_matches(|c| c == '.' || c == '_')`, trunca em `180` chars, fallback `"upload.bin"`.
  - Rejeita ausência de extensão (`400 "Arquivo sem extensão"`) e extensão fora de `SUPPORTED_EXTENSIONS` (`400 "Formato não suportado: ..."`).
  - **Teto real em streaming, envelope multipart e limpeza garantida:** contabiliza bytes **efetivamente lidos** do stream (mesmo sem `Content-Length` ou com `Transfer-Encoding: chunked`) contra `MAI_MAX_UPLOAD_BYTES` (default `536870912` / 512 MiB; JSON bodies <= `2 MiB`; CSV <= `MAI_MAX_CSV_BYTES`), além de limites de partes, cabeçalhos multipart, timeout e concorrência de upload (`Semaphore`). Exceder o limite retorna `413 Payload Too Large` antes de spool completo.
  - **Gravação ancorada e RAII/`Drop` cleanup:** valida `MAI_UPLOAD_DIR` e diretórios pais com `verify_trusted_dir` (`st_uid == geteuid()`, `mode & 0o022 == 0`, POSIX ACLs sem escrita externa), abre/cria o destino via `openat(upload_dir_fd, f"{uuid4_hex}_{filename}", O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW)` com verificação de `S_ISREG` e `(st_dev, st_ino)` dentro do descritor ancorado (zero TOCTOU/symlink). Um guard RAII/`Drop` remove o arquivo temporário via `unlinkat` verificando `(st_dev, st_ino)` em `413`, desconexão/cancelamento do cliente, timeout ou erro de extração/DB (`500`).
  - **Regra única para SHA-256 duplicado (e resposta redigida em rede):** se já existir registro `file` com mesmo `sha256`:
    - Se `existing.path` ainda existir no disco (validado ancorado na raiz autorizada): remove o novo arquivo temporário em `upload_dir`, atualiza `existing.last_seen` e retorna `existing.id`, `existing.edition_id`, `existing.path` (ou apenas `basename` sob redação `O2`).
    - Se `existing.path` não existir mais no disco: mantém o novo arquivo salvo, atualiza `existing.path` e `existing.last_seen` para o novo caminho e retorna-o (redigido para `basename` sob `O2`).

- **REQ14 — Novos Endpoints para Desacoplamento Total do Qt (`mai_qt`) e Superfície de Rede:**

| Método `mai_qt/services.py` | Rota HTTP Rust | Extensões / Campos Chave | Resposta e Status Codes |
| --- | --- | --- | --- |
| `LibraryService.list_books` | `GET /books` | Query: `q`, `collection_id`, `unfiled_only`, `read_status`, `format`, `limit` (`1..=500`). Adiciona `edition.created_at: Optional[datetime]` (para `BookRow.added_at`) e resolve fallback `cover_url` OpenLibrary por ISBN quando `edition.cover_url` nulo. | `200` `PaginatedBooks` (`total, limit, offset, items`) |
| `LibraryService.get_detail` | `GET /books/{edition_id}` | Adiciona `ext: Optional[str]` em `FileDetailSchema` (para `FileRow.fmt`). | `200` `BookDetail`; `404` se ausente |
| `LibraryService.save_detail` | `PATCH /books/{edition_id}` | Aceita `title, subtitle, publisher, pub_year, pages, language, description, rating, read_status, authors, tags, identifiers, series, series_position`. | `200` `BookDetail`; `404` ausente; `409` conflito ID; `422` se `rating` fora de `[0,5]` ou `read_status` inválido (nunca `500` por CHECK SQLite) |
| `LibraryService.delete_editions` | `POST /books/bulk/delete` | Body: `{ edition_ids: [int], delete_disk: bool }`. IDs inexistentes são ignorados (skip, sem 404). `delete_disk` segue contenção de `REQ12`. | `200` `{ deleted: int, deleted_files: int, disk_errors: [str] }` |
| `LibraryService.update_editions_bulk` | `PATCH /books/bulk` | Body: `{ edition_ids, tags?, merge_tags=true, read_status?, rating?, rating_set=false }`. Rota estática prioritária sobre `/books/{edition_id}`. IDs inexistentes ignorados. | `200` `{ updated: int }`; `422` se `rating` ou `read_status` inválidos |
| `LibraryService.get_library_stats` | `GET /stats` | Todos os **27 campos** de `LibraryStats` (`work_count` .. `missing_year_count`), respeitando `MAI_READING_PAGES_PER_HOUR`. `CountStat` serializa `{ "label": str, "count": int }` (`top_authors`, `top_series`, `tag_counts`, `format_counts`) e `YearStat` serializa `{ "year": int, "count": int }` (`year_counts`). | `200` JSON `LibraryStats` |
| `CollectionService.*` | `GET /collections`, `POST /collections`, `PATCH /collections/{id}`, `DELETE /collections/{id}`, `POST/DELETE /collections/{id}/items` | `GET /collections` retorna `{ total_editions, unfiled_count, items: [{ id, name, parent_id, item_count }] }`. Unicidade validada também para `parent_id IS NULL`. | `200`/`201`; `400` nome vazio; `404` `parent_id` inexistente no `POST` ou coleção ausente em `PATCH`/`items`; `409` nome duplicado; `DELETE` idempotente `200 { status: "deleted", deleted: bool }` |
| `SettingsPage` | `GET /system/config` | **DTO de whitelist estrita** (`db_path`, `upload_dir`, `watch_paths`, `organizer_roots`, `provider_timeout`, `google_books_configured: bool`, `pdf_ocr_enabled`, `pdf_ocr_lang`, `pdf_ocr_max_pages`, `organizer_template`, `qt_theme`, `api_host`, `api_port`, `paths_redacted: bool`). Proibido serializar `Settings` direto ou expor `admin_password`, `opds_password`, `api_token` ou `google_books_key`. Em modo redigido (`O2`), campos de diretório/caminho retornam apenas `<redacted>` ou basename. | `200` JSON; `401` se auth requerida |

  - **S1 — Autenticação, Classificação de Listener, Matriz Rota × Credencial e Segurança de Transporte (revisão 6):**
    - **Variáveis autoritativas:** `MAI_ADMIN_USERNAME` (default `"mai"`), `MAI_ADMIN_PASSWORD` (default `"mai"` em `src/mai/core/config.py:26-27`), `MAI_API_TOKEN` (token Bearer opcional pré-configurado) e credencial dedicada somente leitura OPDS `MAI_OPDS_USERNAME` / `MAI_OPDS_PASSWORD`. (**Nota explícita:** `MAI_PASSWORD` não existe no contrato nem no Python.)
    - **Classificação exata do listener (`is_loopback_listener` e `is_network_profile`):**
      - `is_loopback_listener` é avaliada pós-bind sobre a lista real `Vec<SocketAddr>` vinculada ao socket TCP (nunca pela string crua `MAI_API_HOST` nem por `MAI_BIND`): `true` **exclusivamente** quando a lista é não vazia e **todo** `SocketAddr::ip().is_loopback()` (`127.0.0.0/8` ou `::1`). Logo, `0.0.0.0`, `::`, IP de LAN/bridge ou `--host localhost` que ligue qualquer endereço não-loopback resulta `is_loopback_listener = false`.
      - **`is_network_profile = !is_loopback_listener || MAI_BEHIND_TLS_PROXY=1`**: todo proxy reverso TLS (`MAI_BEHIND_TLS_PROXY=1`) ativa integralmente o **perfil de rede** (`S1`, `O2` e proibição de `MAI_ALLOW_UNRESTRICTED_DELETE_DISK`) mesmo com o socket upstream preso em `127.0.0.1`.
    - **Geração CSPRNG, entropia real de tokens e política verificável contra senhas triviais (fail-closed):**
      - *Token CSPRNG automático:* se `MAI_API_TOKEN` estiver **ausente**, `mai-api` gera no boot um segredo CSPRNG de 256 bits (`OsRng`/`getrandom`, 64 chars hex) mantido exclusivamente em RAM (nunca em disco, CLI args ou logs).
      - *Token provisionado (`MAI_API_TOKEN`):* operadores devem gerar tokens por CSPRNG com `>= 128` bits (recomendado 256 bits, ex.: `openssl rand -hex 32` ou `python3 -c 'import secrets; print(secrets.token_urlsafe(32))'`). Comprimento `>= 32` caracteres sozinho **não** equivale a 128 bits de entropia; no boot, se `MAI_API_TOKEN` estiver presente no ambiente, `mai-api` rejeita fail-closed (`exit != 0`) se estiver vazio, contiver whitespace, coincidir com padrões conhecidos/fracos (`"mai-local-token"`, `"changeme"`, etc.), tiver menos de `32` chars, menos de `10` caracteres distintos (`distinct_chars < 10`), padrão cíclico/sequencial trivial, **ou** entropia empírica de Shannon `H < 3.0 bits/char` (`H < 3.2 bits/char` quando hexadecimal puro `[0-9a-fA-F]+`).
      - *Política verificável contra senhas triviais (`is_strong_network_password(pw, username)`):* exigida no perfil de rede (`is_network_profile`) e para habilitar `/auth/login` em modo gerenciado (`ManagedBackend`). Exige: (a) comprimento `>= 12` caracteres (e `<= 1024` bytes); (b) sem ser vazia/apenas espaços e distinta de `username` (case-insensitive e sem conter o username quando `len >= 3`); (c) ausente de denylist embutida de senhas triviais/comuns (`"mai"`, `"admin"`, `"administrator"`, `"password"`, `"changeme"`, `"default"`, `"opds"`, `"ebooks"`, `"library"`, `"secret"`, `"123456789012"`, `"qwertyuiopas"`, etc.); (d) `distinct_chars >= 5` e ausência de repetição simples (`abcabc...`) ou sequência monotônica trivial (`123456...`, `abcdef...`).
      - *Regras fail-closed de boot/endpoints para senhas:*
        - No **perfil de rede (`is_network_profile`)**: se `MAI_ADMIN_PASSWORD` não satisfizer `is_strong_network_password` e não houver `MAI_API_TOKEN` válido/entrópico -> **`mai-api` recusa o boot (`exit != 0`)**; havendo `MAI_API_TOKEN` válido mas `MAI_ADMIN_PASSWORD` ausente/fraca -> **`POST /auth/login` fica desabilitado fail-closed (`401 Credenciais inválidas` + `Cache-Control: no-store`)**. Se `MAI_OPDS_PASSWORD` estiver definida mas não satisfizer `is_strong_network_password` -> **`mai-api` recusa o boot (`exit != 0`)**; se estiver ausente -> HTTP Basic em `/opds/*` fica desabilitado fail-closed (`401`).
        - **Rejeição de pares OPDS × Admin coincidentes:** sempre que `MAI_OPDS_*` estiver configurado, é **proibido** configurar `(MAI_OPDS_USERNAME == MAI_ADMIN_USERNAME && MAI_OPDS_PASSWORD == MAI_ADMIN_PASSWORD)` (em **qualquer** bind, loopback ou rede) — e no perfil de rede é proibido também `MAI_OPDS_PASSWORD == MAI_ADMIN_PASSWORD` mesmo com usernames distintos — usando comparação via digest SHA-256 + `ConstantTimeEq`: em caso de coincidência, **`mai-api` recusa o boot fail-closed (`exit != 0`)**.
    - **Comparação sem curto-circuito e proteção de login/Basic:** validação de `Authorization: Bearer`, `Authorization: Basic` e `POST /auth/login` compara digests SHA-256 de usuário e senha via `subtle::ConstantTimeEq` **sem curto-circuito** (`user_ok & pass_ok` sempre avaliados), impõe limites de tamanho de entrada (header Auth `<= 4 KiB`, usuário `<= 256 B`, senha `<= 1024 B`), responde `401` uniforme (`{"detail":"Credenciais inválidas"}`), aplica rate limit/backoff limitado em falhas consecutivas, emite `Cache-Control: no-store` no `POST /auth/login` e redige `Authorization`, `Cookie`, senhas, tokens, `google_books_key` e o corpo de `/auth/login` de todos os logs/traces.
    - **Matriz Rota × Credencial:**

| Grupo de Rotas | Loopback Local Padrão | Loopback Gerenciado (`ManagedBackend` / `MAI_REQUIRE_AUTH_LOOPBACK=1`) | Perfil de Rede (`is_network_profile`: Não-Loopback ou `MAI_BEHIND_TLS_PROXY=1`) |
| --- | --- | --- | --- |
| `GET /health` | Público (`{ status, db }`) | Público (`{ status, db }`) | Público (`{ status, db }`) |
| `POST /auth/login` | Apenas `MAI_ADMIN_*` válidos (`401` c.c.); nunca `MAI_OPDS_*` | **Desabilitado fail-closed (`401` + `Cache-Control: no-store`)** se `MAI_ADMIN_PASSWORD` não for explicitamente forte (`is_strong_network_password`); **nunca** aceita `"mai"`; nunca aceita `MAI_OPDS_*` | Apenas `MAI_ADMIN_*` satisfazendo `is_strong_network_password`; desabilitado fail-closed (`401`) se fraca/padrão; nunca aceita `MAI_OPDS_*` |
| `GET /opds/catalog` | Aberto local (com check `Host`/`Origin`) ou Bearer/Basic | Bearer admin ou Basic (`MAI_OPDS_*` dedicada, fallback `MAI_ADMIN_*` só se `MAI_OPDS_*` ausente) | Obrigatório Bearer admin **ou** Basic com `MAI_OPDS_*` dedicado forte (`401 WWW-Authenticate: Basic`) |
| `GET /opds/file/{id}` | Obrigatório Basic (`MAI_OPDS_*`, fallback `MAI_ADMIN_*` em loopback p/ compat.) ou Bearer admin | Obrigatório Bearer admin ou Basic (`MAI_OPDS_*`, fallback `MAI_ADMIN_*` se `MAI_OPDS_*` ausente) | Obrigatório Bearer admin **ou** Basic com `MAI_OPDS_*` dedicado forte (`MAI_OPDS_*` nunca acessa outras rotas) |
| Catálogo, Revisão, Organizador, Import, Files, Review, Social, Tasks, Config, `/dashboard/organize`, `/static`, `/app`, `WS /ws/status` | Sem atrito apenas com `Host` + `Origin` estritos (sem cross-site); **nunca** aceita `MAI_OPDS_*` | Obrigatório **Bearer admin** (`MAI_API_TOKEN` CSPRNG) + `Host`/`Origin` estritos; **nunca** Basic nem `MAI_OPDS_*` | Obrigatório **Bearer admin** + `Host`/`Origin` estritos; **nunca** HTTP Basic nem `MAI_OPDS_*` |

    - **Segurança de transporte (HTTPS / WSS):**
      - Em exposição não-loopback (LAN/Internet), é obrigatório canal cifrado e autenticado (**HTTPS / WSS**) via proxy reverso confiável terminando TLS/WSS com upstream preso em `127.0.0.1` (inacessível diretamente da rede) e `MAI_BEHIND_TLS_PROXY=1`.
      - Por padrão, `mai-api` recusa subir em HTTP/WS puro sobre listener não-loopback (**fail-closed**), exceto quando `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1` estiver explicitamente definido para rede bridge privada/dev isolada (como a comunicação interna `qt -> http://api:8000` em `docker-compose.yml` mantendo `${MAI_BIND:-127.0.0.1}:8000` no host), emitindo `WARN` explícito no boot e nunca mascarando o risco de exposição sem TLS.
    - **Fluxo de clientes (`mai_qt` na Fatia 4):**
      - *Desktop local (`ManagedBackend` em `src/mai_qt/backend_runner.py`):* gera token CSPRNG de 256 bits por execução (`secrets.token_hex(32)`), injeta `MAI_API_TOKEN` e `MAI_REQUIRE_AUTH_LOOPBACK=1` por variável de ambiente no subprocesso `mai-api --host 127.0.0.1 --port <p>` (nunca em args nem em disco) e entrega o token em memória ao `BackendClient`. Sem `MAI_ADMIN_PASSWORD` forte explícita no ambiente, **`POST /auth/login` permanece desabilitado** (`401`) nesse modo e `mai_qt` autentica exclusivamente via `Authorization: Bearer <MAI_API_TOKEN>`.
      - *Docker / remoto (`BackendClient` em `src/mai_qt/services.py`):* usa `MAI_API_TOKEN` CSPRNG se definido ou autentica via `POST /auth/login` com `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` fortes provisionados no ambiente (proibido `"mai"` hardcoded em produção; `docker-compose.yml` atualizado na Fatia 4 para exigir credenciais fortes provisionadas sem fallback `"mai"` em rede); envia `Authorization: Bearer <token>` em HTTP e no handshake WS (nunca em query string), re-autentica uma vez após `401` e suporta respostas redigidas usando `file_id` / `/opds/file/{file_id}` quando caminhos locais não estiverem disponíveis.

  - **O2 — Redação de Caminhos por Padrão em Rede em Toda a API (revisão 5):**
    - Em listener **não-loopback** ou `MAI_BEHIND_TLS_PROXY=1`, a redação de caminhos pelo servidor é **LIGADA POR PADRÃO** em toda a API e mensagens de erro.
    - `?redact_paths=true` reforça a política (liga a redação inclusive em loopback); `?redact_paths=false` é ignorado e **nunca** enfraquece a política do servidor. Caminhos completos só são emitidos em perfil loopback local autenticado ou com opt-in operacional explícito `MAI_EXPOSE_FULL_PATHS=1` (documentado exclusivamente para bridge privado gerenciado com volume `${HOME}:${HOME}:ro`, nunca para rede externa).
    - **Cobertura completa sob redação ativa:**
      1. `GET /books`, `GET /books/{id}`, `PATCH /books/{id}`, `GET /review-pending`: `files[].path` e `file_path` retornam apenas `basename` (mantendo `file_id` e links `/opds/file/{id}`).
      2. `GET /system/config`: campos `db_path`, `upload_dir`, `watch_paths`, `organizer_roots` retornam `<redacted>` ou apenas basename/alias, e `paths_redacted: true`.
      3. `POST /organize/preview`, `POST /organize/apply/{id}`, `POST /organize/rollback/{id}`, `GET /organize/{id}` (e `/organize/manifests*`): `manifest.root` -> `<redacted>`, `src_path`/`dst_path` -> apenas `basename` (e `reason` sem prefixos de diretório do servidor).
      4. `POST /files/attach`, `POST /import/upload`, `POST /import/scan`, `POST /import/watch`: `path`/`paths` na resposta retornam apenas `basename` (e `file_id`); erros `400`/`403`/`404`/`500` nunca ecoam caminhos do SO.
      5. `GET /tasks`, `GET /tasks/{id}` (`payload` e `result_json`): suprimem/redigem caminhos absolutos (retornando no máximo `basename`, contadores e códigos sanitizados de erro).
      6. `disk_errors` (`DELETE /books/{id}`, `DELETE /files/{id}`, `POST /books/bulk/delete`): retornam apenas `{ file_id }` / `basename` + código sanitizado (sem mensagem bruta `io::Error` com path do host).
      7. `GET /opds/catalog`: expõe exclusivamente URLs `/opds/file/{file_id}` (nunca caminhos em disco, em nenhum modo).

  - **Fronteira de Navegador (`Host`, `Origin`, CORS e WebSocket) — `REQ10`/`REQ14` (revisão 5):**
    - **CORS fechado por padrão:** política `deny-all` cross-origin; libera cabeçalhos `Access-Control-Allow-*` somente para origens listadas explicitamente em `MAI_CORS_ORIGINS`.
    - **Validação de `Host` em todos os modos (inclusive loopback):** rejeita com `403 Forbidden` cabeçalho `Host` ausente ou divergente de `127.0.0.1[:port]`, `[::1][:port]`, `localhost[:port]` (em loopback, conferindo porta vinculada) ou de `MAI_ALLOWED_HOSTS` (em não-loopback/proxy), mitigando DNS rebinding.
    - **Validação de `Origin` em rotas sensíveis, mutações, `/system/config` e `WS /ws/status`:** ausência de `Origin` é aceita para clientes nativos (`mai_qt`, CLI, `httpx`, leitores OPDS); quando `Origin` estiver presente (navegadores), exige mesma origem compatível com `Host` válido ou origem explícita de `MAI_CORS_ORIGINS` — caso contrário rejeita com `403 Forbidden` antes de executar a rota ou aceitar o handshake WebSocket.
    - **Tabela de Quebras Deliberadas de Contrato (Python -> Rust):**

| Item / REQ | Comportamento Python Atual | Novo Contrato Rust (Deliberado) | Motivo / Impacto |
| --- | --- | --- | --- |
| `REQ1` (`isbn13`) | Aceita `str.isdigit()` Unicode e não valida checksum ISBN-10 | Exige `is_ascii_digit()` e checksum módulo 11 válido para ISBN-10 | Evita falsos positivos de ISBN na ingestão e Goodreads |
| `REQ2` (`reconcile`) | Fila de revisão `[0.65, 0.84]`; lacuna `(0.84, 0.85)` órfã | Faixa contígua `[0.65, 0.85)` no default | Elimina itens com score `0.845` fora da auto-aceitação e da revisão |
| `REQ3` (`namer`) | `SafeDict` retorna `""` em chave desconhecida; `{{`/`}}` viram literal | `TemplateError` (`skipped`) em chave desconhecida ou `{{`/`}}` | Evita nomes de pasta/arquivo silenciosamente corrompidos por typo |
| `REQ8` (`providers`) | Timeout fixo `15s` (exceto ratings) e sem retry | `MAI_PROVIDER_TIMEOUT` global + até 2 retries exponenciais em `429`/`5xx` | Resiliência contra throttling transitório |
| `REQ10/14` (`WS`/`Browser`) | `/ws/status` aceita sem auth, `Host` ou `Origin`; `queue.py` grava `str(exc)` | Auth + `Host`/`Origin` antes do upgrade WS; sem `?token=`; CORS `deny-all`; códigos sanitizados | Bloqueia CSWSH, DNS rebinding e vazamento de stack/paths |
| `REQ11–13` (`FS Roots`) | Aceita `manifest.root`/`paths` arbitrários do cliente; `canonicalize` | Raízes separadas do operador + traversal ancorado `openat`/`openat2` (`RESOLVE_NO_SYMLINKS`) | Fecha path traversal, TOCTOU e ataque por symlinks |
| `REQ12/14/15` (`S1`) | `POST /auth/login` retorna string fixa `"mai-local-token"` | CSPRNG 256 bits / `MAI_API_TOKEN` forte + fail-closed sem `"mai"` em rede + credencial OPDS separada | Elimina token estático, senha padrão em rede e escalada OPDS->Admin |
| `REQ12/14/16` (`O2`) | Rotas abertas sem auth em `0.0.0.0` e exposição integral de paths | Auth obrigatória + redação de paths **ligada por padrão** em toda API/erros em rede | Impede enumeração de catálogo/diretórios do servidor em rede |

- **REQ15 — Paridade de CLIs e Variáveis `MAI_*` (`mai-cli`):**
  - Expor entrypoints `mai-api`, `mai-init-db`, `mai-import`, `mai-organize`, `mai-social` (multi-call `argv[0]` + binários/symlinks) aceitando exatamente as flags existentes em Python + `--host`/`--port` em `mai-api`.
  - Respeitar todas as variáveis `MAI_*` de `src/mai/core/config.py` (`MAI_ADMIN_USERNAME`, `MAI_ADMIN_PASSWORD` — nunca `MAI_PASSWORD`) + `MAI_LIBRARY_DIR` (`docker-compose.yml`) + extensões de segurança/runtime desta spec: `MAI_MAX_UPLOAD_BYTES`, `MAI_MAX_CSV_BYTES`, `MAI_TASK_MAX_ATTEMPTS`, `MAI_API_TOKEN`, `MAI_OPDS_USERNAME`, `MAI_OPDS_PASSWORD`, `MAI_ORGANIZER_ROOTS`, `MAI_ALLOWED_SOURCE_ROOTS`, `MAI_REQUIRE_AUTH_LOOPBACK`, `MAI_BEHIND_TLS_PROXY`, `MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP`, `MAI_EXPOSE_FULL_PATHS`, `MAI_CORS_ORIGINS`, `MAI_ALLOWED_HOSTS`, `MAI_WS_MAX_CONNECTIONS` e (somente testes) `MAI_OPENLIBRARY_BASE_URL`, `MAI_GOOGLE_BOOKS_BASE_URL`, `MAI_BOOKBRAINZ_BASE_URL`.

- **REQ16 — Desacoplamento de `src/mai_qt/` e Empacotamento (Fatia 4):**
  - Remover **todos** os imports `mai.*` em `src/mai_qt/`:
    - `src/mai_qt/services.py`: `LibraryService` e `CollectionService` passam a delegar para `BackendClient` (HTTP), autenticando via `MAI_API_TOKEN` injetado pelo `ManagedBackend` ou `/auth/login` com credenciais provisionadas e operando por `file_id` / `/opds/file/{file_id}` quando paths estiverem redigidos.
    - `src/mai_qt/widgets/settings_page.py`: consome `GET /system/config` via `BackendClient` (tratando campos redigidos sem presumir path local no host; lê `MAI_QT_THEME`/`.env` via helper local em `mai_qt`, sem `mai.core.config`).
    - `src/mai_qt/backend_runner.py`: `ManagedBackend` gera `MAI_API_TOKEN` CSPRNG (256 bits), sobe `mai-api` (`--host 127.0.0.1 --port <p>`) passando `MAI_API_TOKEN` e `MAI_REQUIRE_AUTH_LOOPBACK=1` por env e entrega o token em RAM ao `BackendClient`.
    - `src/mai_qt/app.py` e `src/mai_qt/theme.py`: remover `apply_schema()`, `--internal-api` Python e `from mai.core.logging import logger` (usar `logging.getLogger("mai_qt")` padrão).
  - Atualizar `Dockerfile` (multi-stage build compilando Rust sem feature `test-failpoints` e copiando apenas o binário final para o runtime + `poppler-utils` e `tesseract-ocr`), `docker-compose.yml` (remover fallback inseguro `:-mai` quando exposto e documentar perfil TLS vs bridge privada), `scripts/build_executable.sh` e `packaging/mai.spec` (embutindo o binário `mai-api` compilado no bundle `dist/mai-qt/`).

---

## 3. Formalize — Plano em Fatias, Escopo F1 e Rastreabilidade

### 3.1 Cronograma de Fatias e Critério de Bloqueio

- **Fatia 1 (`mai-core` + `mai-db` + FTS5 conjunto):** `REQ1..REQ6` com `cargo test`, `proptest`, golden corpus Python (`rapidfuzz` + `namer` + `isbn`), atualização de `db/schema.sql`, `src/mai/db/init.py` e `src/mai/db/indexer.py` para `contentless_delete=1` + triggers com `DELETE FROM search WHERE rowid=OLD.id` (mantendo `.venv/bin/pytest -q` verde), backup online verificado com `PRAGMA integrity_check` e teste "renomear -> termo antigo some". *Não depende de TLA+.*
- **Fatia 2 (`mai-extract` + `mai-providers`):** `REQ7..REQ8` com geração prévia de baseline PyMuPDF sobre `beta_pack/`, `cargo test` e `wiremock`.
- **Fatia 3 (Modelos F1 verificados -> `mai-runtime` + `mai-api` + `mai-cli`):**
  1. **Pré-requisito F1 + Segurança (Revisão 8 — aguardando parecer final de Segurança):** `docs/specs/tla/Organizer.tla` (revisão 2, R1/R2) e `TaskQueue.tla` aprovados em `VERIFIED_MODEL_BOUNDED` e `G1`/`4a` encerrados (`VSDD Reviewer` seq. 667/727 e `Security & Privacy Reviewer` seq. 726); emenda cirúrgica `4b` incorporada na revisão 8 (`§2.2 REQ11`) aguardando parecer final favorável do `Security & Privacy Reviewer` antes de iniciar a implementação.
  2. **Implementação:** implementar `REQ9..REQ15` (incluindo `S1` com entropia/política verificável/modo gerenciado, `O2`, raízes autorizadas + fronteira efetiva de escritores `verify_trusted_dir` + identidade `(st_dev, st_ino)` + temporários comprovados via `staging_tmp_path`/`dev`/`ino`, fronteira `Host`/`Origin`/CORS/WS e hardening) com correspondência modelo–código (`#[cfg(feature = "test-failpoints")]`) e bateria de contrato caixa-preta `tests/contract/`.
- **Fatia 4 (Desacoplamento `mai_qt` + Docker/Packaging):** `REQ16`, zero imports `mai.*` em `src/mai_qt/`, atualização de `Dockerfile`/`docker-compose.yml`/`packaging`, validação final com `VSDD Reviewer` + `Security & Privacy Reviewer`.

### 3.2 Escopo Formal F1 (`Organizer.tla` e `TaskQueue.tla`)

1. **`Organizer.tla` (REQ11 — revisão 2, R1/R2 verificados em TLC 2.19):**
   - **Arquivos:** `docs/specs/tla/Organizer.tla` (444 linhas, SHA-256 `f82ac018766ef06eb08460946859fb66054fc3fe2aa569d60e3b9076f0b48ae5`) e `docs/specs/tla/Organizer.cfg` (13 linhas, SHA-256 `77ea2bd45565bf79f72ce25d880a6b1408533d6f3c0a3003e431761e9a834296`).
   - **Correções R1 e R2 aplicadas:**
     - **R1 (`NoOverwrite` não-vacuo):** `overwritten'` é instrumentado via `WillOverwrite(target, disk) == disk[target] # "NONE"` em **todas** as ações que escrevem/movem em disco (`DisplaceDstToKeepFs`, `MoveDirect`, `ExdevCopyTmp`, `ExdevMoveTmpToDst`, `MoveBackToSrc`, `RestoreDisplacedFromKeep`), complementado pela propriedade de transição direta `DiskTransitionNoOverwrite == [][\A p \in Paths : (disk[p] # "NONE" /\ disk'[p] # "NONE") => disk'[p] = disk[p]]_vars`.
     - **R2 (Separação FS vs DB + crash intermediário):** `DisplaceDstToKeep` foi dividido em `DisplaceDstToKeepFs(o)` (apenas `disk`) e `CommitDisplacedDb(o)` (apenas `db_path`), permitindo `Crash` entre ambos; todos os sub-passos de `BootReconcileApply(o)` tocam apenas `disk` ou apenas `db_path`/`op_status`, e `Crash` zera o estado volátil `exdev_staged` em RAM.
   - **Variáveis/Estados:** `manifest_status`, `op_status`, `disk`, `db_path`, `displaced_file`, `displaced_keep`, `exdev_staged`, `watcher_running`, `watcher_saved`, `lock_holder`, `crashes`, `overwritten`.
   - **Limites declarados e hipóteses de ambiente (`Organizer.cfg`):**
     1. *Escopo finito:* `Ops = {1, 2}`, `Books = {"b1", "b2", "b3"}`, `MaxCrashes = 2`, sem deleção externa concorrente de arquivos.
     2. *Contenção com ingestão (`IngestIdleStep`):* `IngestIdleStep` modela stuttering fora de `lock_holder = "organizer"`; nenhuma ação concorrente adquire `lock_holder = "ingest"` (a disputa real de lock fica a cargo do teste de concorrência em `mai-runtime`).
     3. *Estado inicial do watcher:* `watcher_running` e `watcher_saved` iniciam `TRUE`; o cenário inicialmente parado (`watcher_saved = FALSE`) é coberto por teste unitário/integração na Fatia 3.
     4. *Alcance da vivacidade:* `EventualBatchCompletion` verifica que todo comportamento alcança ao menos um primeiro estado terminal (`"applied"`, `"rolled_back"` ou `"failed"`), não provando conclusão ilimitada de rollbacks disparados posteriormente pelo usuário.
   - **Propriedades verificadas (`-workers 1`, `0 errors`, `702 states generated`, `419 distinct states`, profundidade `22`):**
     - Invariantes: `TypeOK`, `NoOverwrite`, `NoLostBookFile`, `ManifestConsistency`, `UniquePaths`, `WatcherRestored`.
     - Propriedades temporais: `DiskTransitionNoOverwrite` e `EventualBatchCompletion`.
     - **Anti-vacuidade (4 invariantes violados pelo TLC):** `NotApplied` (387 gerados / 254 distintos, prof. 11), `NotRolledBack` (535 / 323, prof. 13), `NotFailed` (88 / 70, prof. 7) e **`NotCrashBetweenDisplaceFsAndDb`** (20 gerados / 17 distintos, prof. 5 — demonstrando `State 4: DisplaceDstToKeepFs` -> `State 5: Crash` com `lock_holder = "none"`, `manifest_status = "applying"`, `disk["keep1"] = "b3"` e `db_path["b3"] = "dst1"`, recuperado por `BootReconcileApply`).
     - **Mutações negativas isoladas (`/tmp`, removendo guarda `disk[DstPath(o)] = "NONE"` de `MoveDirect`):**
       - `.cfg` completo: `Error: Invariant NoOverwrite is violated.` (`9` estados gerados, `7` distintos, prof. `4`, exit `12`).
       - `NoOverwrite` isolado (`-deadlock`, sem `NoLostBookFile`/temporais): `Error: Invariant NoOverwrite is violated.` (`9` gerados, `7` distintos, prof. `4`, exit `12`).
       - `DiskTransitionNoOverwrite` isolada (`-deadlock`): `Error: Action property DiskTransitionNoOverwrite is violated.` (`9` gerados, `7` distintos, prof. `4`, exit `13`).
   - **Plano passo a passo de `model_code_correspondence` (Fatia 3 — `rust/crates/mai-runtime/src/organizer.rs` + `#[cfg(feature = "test-failpoints")]`):**

| Ação TLA+ (`Organizer.tla`) | Etapa Observável em Rust (`organizer.rs`) | Ponto de Falha Injetável (`MAI_TEST_FAILPOINT`) |
| --- | --- | --- |
| `StartApply` | Adquire `OperationLock::Organizer`, pausa `FileWatcher`, salva `watcher_state` e grava `organize_manifest.status='applying'` | `organize_after_start_apply` |
| `MarkMoving(o)` | `BEGIN IMMEDIATE` grava `op.status='moving'`, `displaced_file_id`, `displaced_keep_path` | `organize_after_mark_moving` |
| `DisplaceDstToKeepFs(o)` | `renameat2(dst_dir_fd, dst_name, dst_dir_fd, keep_name, RENAME_NOREPLACE)` sem commit DB | `organize_after_displace_fs` (exercita R2) |
| `CommitDisplacedDb(o)` | `BEGIN IMMEDIATE` atualiza `file.path = displaced_keep_path` para `displaced_file_id` | `organize_after_displace_db` |
| `MoveDirect` / `ExdevCopyTmp` / `ExdevMoveTmpToDst` / `ExdevUnlinkSrc` | `safe_move_anchored` via `openat2(RESOLVE_NO_SYMLINKS)` + `RENAME_NOREPLACE` / `.mai.tmp` + `sync_all` + `unlinkat` | `organize_after_exdev_copy_tmp`, `organize_after_exdev_move_dst`, `organize_after_move_before_commit` |
| `CommitOpDone(o)` / `FinishApply` | Commit `op.status='done'`, `file.path=dst`, `dst_sha256`, `FtsIndexer`; ao fim atualiza manifesto e restaura watcher via `Drop` | `organize_after_commit_op_done` |
| `StartRollback`..`CommitOpReverted` / `BootReconcile*` | Revalida raízes autorizadas + `DirFd`; `MoveBackToSrc` -> `RestoreDisplacedFromKeep` -> transação única `CommitOpReverted` | `organize_rollback_after_move_src`, `organize_rollback_after_restore_keep`, `organize_rollback_before_commit` |

2. **`TaskQueue.tla` (REQ10 — verificado em TLC 2.19):**
   - **Arquivos:** `docs/specs/tla/TaskQueue.tla` e `docs/specs/tla/TaskQueue.cfg`.
   - **Variáveis/Estados:** `task_status[t] \in {"pending", "running", "done", "failed"}` (`pending` representa `queued` na tabela `task`), `attempts[t] \in Nat`, `owner_proc \in {"none", "p1", "p2"}` (`flock`), `boot_recovered \in BOOLEAN`, `worker_task[w] \in Tasks \cup {0}`, `crashes \in 0..MaxCrashes`, `double_claimed \in BOOLEAN`.
   - **Constantes declaradas (`TaskQueue.cfg`):** `NumTasks = 3`, `Workers = {"w1", "w2"}`, `Procs = {"p1", "p2"}`, `MAX_ATTEMPTS = 2`, `MaxCrashes = 3` (escolhido `MaxCrashes > MAX_ATTEMPTS` para exercer a transição `BootRecover -> failed`, detectada pela checagem anti-vacuidade).
   - **Propriedades verificadas (`0 errors`, `50425 states generated`, `16602 distinct states`, profundidade `24`):**
     - `TypeOK`, `NoDoubleClaim`, `BoundedAttempts` (`\A t \in Tasks: attempts[t] <= MAX_ATTEMPTS`), `BootRecoverySafety`, `TerminalStability` (`[][...]` monotônico) e `EventuallyAllTerminal` (`<>(\A t \in Tasks: task_status[t] \in {"done", "failed"})`).
     - **Anti-vacuidade:** `NotAllDone` (1471 estados / 588 distintos) e `NotBootFailed` (`task_status[t] = "failed" /\ attempts[t] = MAX_ATTEMPTS`, 13691 estados / 4757 distintos) foram violados pelo TLC.
     - **Mutações negativas isoladas (`/tmp`):** (A) permitir `ClaimTask` em tarefa `running` -> TLC viola `NoDoubleClaim` (63 estados / 39 distintos); (B) ignorar `MAX_ATTEMPTS` em `BootRecover` -> TLC viola `BoundedAttempts` (23735 estados / 8279 distintos).

### 3.3 Tabela Completa de Rastreabilidade

| Requisito | Propriedade / Critério | Tarefa / Fatia | Alvo (Planejado) | Checagem + Resultado Esperado | Evidência |
| --- | --- | --- | --- | --- | --- |
| REQ1 | `INV_ISBN_NO_PANIC`, dígitos ASCII, checksum ISBN-10/13 | Fatia 1 (`T1.1`) | `rust/crates/mai-core/src/{text,isbn}.rs` | `cargo test -p mai-core` + `proptest` com vetores explícitos (`0441569595`, `123456789X`, `1234567890`, `12X4567890`, não-ASCII) | `pendente` |
| REQ2 | Port `WRatio`/`token_sort_ratio` sem pré-processamento, sort estável, `[0.65, 0.85)` | Fatia 1 (`T1.2`) | `rust/crates/mai-core/src/matching.rs` | `cargo test -p mai-core` contra corpus golden `>= 100` pares do Python (`<= 1e-4`) + `test_matching_auto_accept` | `pendente` |
| REQ3 | Gramática fechada de template, fallback `.`/`..` -> `sem_nome`, truncamento 255B | Fatia 1 (`T1.3`) | `rust/crates/mai-core/src/namer.rs` | `cargo test -p mai-core` com vetores Python + templates inválidos (`{0}`, `{title:.10}`, `{`) + strings > 255B UTF-8 | `pendente` |
| REQ4 | Paridade Goodreads CSV (10 opções, `dry_run` sem escrita) | Fatia 1 (`T1.4`) | `rust/crates/mai-core/src/social.rs`, `mai-db/src/social.rs` | `cargo test -p mai-core -p mai-db` espelhando `tests/test_goodreads_sync.py` -> contadores/tags idênticos | `pendente` |
| REQ5 | `contentless_delete=1` (Python+Rust), backup online + `integrity_check`, proteção `var/data/mai.db` | Fatia 1 (`T1.5`) | `db/schema.sql`, `src/mai/db/{init,indexer}.py`, `rust/crates/mai-db/src/schema.rs` | `cargo test -p mai-db` em cópia temporária legada + `.venv/bin/pytest -q` -> backup online `ok`, rebuild completo e aborto se backup falhar | `pendente` |
| REQ6 | Retry `SQLITE_BUSY` 5s, sem workers Python simultâneos, `FtsIndexer`, `DISTINCT`, unicidade raiz | Fatia 1 (`T1.6`) | `rust/crates/mai-db/src/{pool,fts,books,stats,collections}.rs` | `cargo test -p mai-db` incluindo "renomear título/autor/tag -> termo antigo não retorna mais", concorrência e conflito raiz `409` | `pendente` |
| REQ7 | Streaming SHA-256, EPUB/MOBI/PDF + fallback OCR sem vazar tmp nem quebrar DRM | Fatia 2 (`T2.1`) | `rust/crates/mai-extract/src/{hash,epub,mobi,pdf,ocr}.rs` | `cargo test -p mai-extract` comparando contra baseline PyMuPDF de `beta_pack/` + mock `tesseract` | `pendente` |
| REQ8 | `MAI_PROVIDER_TIMEOUT`, backoff 429/5xx, falha parcial, override URLs de teste | Fatia 2 (`T2.2`) | `rust/crates/mai-providers/src/{openlibrary,google_books,bookbrainz}.rs` | `cargo test -p mai-providers` com `wiremock` (200, 429->200, 500, timeout) | `pendente` |
| REQ9 | Zero I/O bloqueante no executor Tokio; `notify` (`Create`/`Modify`) + debounce | Fatia 3 (`T3.1`) | `rust/crates/mai-runtime/src/{watcher,blocking}.rs` | `cargo test -p mai-runtime` (debounce agrupa rajada; `/health` < 50ms sob ingestão) | `pendente` |
| REQ10 | **F1** `NoDoubleClaim`, `BoundedAttempts`, `BootRecoverySafety`, `TerminalStability`, `EventuallyAllTerminal`, `flock`, `attempts`, WS pré-upgrade + `result_json` sanitizado | Fatia 3 (`T3.2`) | `docs/specs/tla/TaskQueue.{tla,cfg}`, `rust/crates/mai-runtime/src/queue.rs` | `tlc TaskQueue.tla` (`VERIFIED_MODEL_BOUNDED`: 16602 estados distintos, 0 erros) + teste multi-instância, reboot, WS `Host`/`Origin`/401 pré-upgrade e códigos sanitizados | `VERIFIED (modelo F1); código/WS pendentes` |
| REQ11 | **F1** `NoOverwrite`, `DiskTransitionNoOverwrite`, `NoLostBookFile`, `ManifestConsistency`, `UniquePaths`, `WatcherRestored`, raízes autorizadas + `openat`/`openat2` ancorado | Fatia 3 (`T3.3`) | `docs/specs/tla/Organizer.{tla,cfg}`, `rust/crates/mai-runtime/src/organizer.rs` | `tlc Organizer.tla` (`VERIFIED_MODEL_BOUNDED`: 419 estados distintos, 0 erros) + harness de falhas (`test-failpoints`) + traversal sem symlinks + raízes origem/destino | `VERIFIED (modelo F1 rev.2); código pendente` |
| REQ12 | Paridade 13 rotas (`S1` matriz rota×credencial, fail-closed em rede, `/files/attach` DB-only) + `delete_disk` pós-commit ancorado + bateria caixa-preta | Fatia 3 (`T3.4`) | `rust/crates/mai-api/src/routes/*.rs`, `tests/contract/` | `cargo test -p mai-api` + bateria caixa-preta `tests/contract/` contra `mai-api` Rust | `pendente` |
| REQ13 | Sanitização upload (`.strip("._")`, `uuid4_`), teto streaming sem `Content-Length`, `openat` + `Drop` cleanup, regra SHA-256 | Fatia 3 (`T3.5`) | `rust/crates/mai-api/src/routes/imports.rs` | `cargo test -p mai-api` + casos caixa-preta de upload `413`/abort, traversal, symlink e `test-failpoints` | `pendente` |
| REQ14 | Contratos Qt (`LibraryStats`, `CountStat`/`YearStat`) + `S1` (listener real, TLS/WSS, matriz credenciais) + `O2` (redação default em rede em toda API) + `Host`/`Origin`/CORS | Fatia 3 (`T3.6`) | `rust/crates/mai-api/src/routes/{stats,collections,books,system}.rs` | `cargo test -p mai-api` + testes caixa-preta para matriz rota×credencial, listener não-loopback, redação default em erros/rotas e CORS/`Host`/`Origin` | `pendente` |
| REQ15 | Paridade CLIs e todas variáveis `MAI_*` (`MAI_ADMIN_*`, `MAI_OPDS_*`, raízes, TLS/proxy, `Host`/`Origin`/CORS) | Fatia 3 (`T3.7`) | `rust/crates/mai-cli/src/main.rs` | Testes CLI (`assert_cmd`) para todos os subcomandos, fail-closed de boot e overrides `MAI_*` | `pendente` |
| REQ16 | Zero imports `mai.*` em `src/mai_qt/` (`ManagedBackend` + `BackendClient` auth/redação) + Docker multi-stage + Compose seguro + bundle PyInstaller | Fatia 4 (`T4.1`) | `src/mai_qt/{services,backend_runner,app,theme}.py`, `settings_page.py`, `Dockerfile`, `docker-compose.yml`, `packaging/mai.spec`, `scripts/build_executable.sh` | `grep` zero `from mai.` em `src/mai_qt/`; `pytest -q` (offscreen Qt contra `mai-api` Rust), `docker build` e `./scripts/build_executable.sh` | `pendente` |

---

## 4. Challenge — Autodesafio, Achados da Revisão Independente e Resoluções

- **Modo:** **Revisão independente obrigatória (Nível 2 de `vsdd.md`)**.
- **Histórico de revisão:**
  - *Revisão 1 (`d087ed0b...59867cdb8`, seq. 350):* `VSDD Reviewer` registrou **16 achados obrigatórios** (nº 1–8 bloqueando Fatia 1) e 9 achados opcionais.
  - *Revisão 2 (`c68a1980...fa87c59d`, seq. 372):* `VSDD Reviewer` apontou bloqueios **A e B** e pendências **P1–P5 / O1–O2**.
  - *Revisão 3 (`350e6d5a...58af384`, seq. 401):* aprovou liberação da Fatia 1 e Fatia 2 (`REQ1..REQ8` `SATISFIED` após correções da Fatia 2).
  - *Revisão 4 (`83e80421...e83822`, seq. 626–627):* `VSDD Reviewer` apontou `R1`/`R2` no modelo `Organizer.tla` e `Security & Privacy Reviewer` apontou 5 bloqueantes de segurança (`S1` credenciais/escopo/transporte, `O2` redação default, raízes autorizadas/TOCTOU, WS/CORS/`Host`/`Origin`) + hardening.
  - *Revisão 5 (`2adfd886...a22f03`, seq. 666–667):* `VSDD Reviewer` aprovou `Organizer.tla` (rev. 2) e `TaskQueue.tla` em `VERIFIED_MODEL_BOUNDED` (fechando `R1`/`R2` com ressalva de entropia); `Security & Privacy Reviewer` encerrou os itens 2, 3 e 5 e apontou 2 bloqueantes remanescentes nos itens 1 e 4.
  - *Revisão 6 (`f164ef48...352b`, seq. 691, 703):* `Security & Privacy Reviewer` encerrou o item 1 (`S1`) e manteve o item 4 aberto por dois subitens (`4a` fronteira efetiva de escritores + flag do `linkat`, `4b` comprovação exata de temporários sem fallback por nome); `VSDD Reviewer` confirmou compatibilidade com `REQ5`/`REQ11` e apontou `G1` (antecipação de fechamento no checklist).
  - *Revisão 7 (`5f9131f0...9640`, seq. 726–727):* `VSDD Reviewer` encerrou `G1` e aprovou o aspecto VSDD condicionado à Segurança; `Security & Privacy Reviewer` encerrou `4a` e manteve apenas `4b` aberto (exigir `staging_tmp_dev`/`staging_tmp_ino` obrigatoriamente não nulos na linha `:215`).
  - *Revisão 8 (atual — aguardando parecer final de Segurança):* torna **obrigatórios e não nulos** todos os três campos (`staging_tmp_path`, `staging_tmp_dev`, `staging_tmp_ino`) antes de autorizar `unlinkat` em `4b`, preservando intacto o arquivo em disco e limpando apenas a referência lógica se qualquer campo for `NULL` ou divergir, mantendo `docs/specs/tla/*` intactos e o checkbox conjunto desmarcado (`[ ]`).

| Achado / Bloqueio / Emenda | Resolução Incorporada até a Revisão 8 | Seção / REQ |
| --- | --- | --- |
| **Bloq. 4b rev. 7 (`REQ11` Identidade obrigatória do temporário)** | Removido `"quando persistidos"` em `REQ11`: exige obrigatoriamente `staging_tmp_path IS NOT NULL`, `staging_tmp_dev IS NOT NULL` e `staging_tmp_ino IS NOT NULL` com correspondência exata de caminho, dispositivo, inode e `S_ISREG` via `fstatat(..., AT_SYMLINK_NOFOLLOW)` antes de `unlinkat`; se algum for `NULL` ou divergir, preserva o arquivo intacto e limpa apenas a referência lógica `staging_tmp_* = NULL`. | `REQ11` (`:215`, `:231`) |
| **Bloq. 4a/4b + G1 rev. 6 (`REQ11–13`, Checklist)** | Substituído `0o002` por `verify_trusted_dir` (`st_uid == geteuid()`, `mode & 0o022 == 0`, checagem POSIX ACL via xattr e modelo de ameaça explícito sobre mesmo UID); corrigido `linkat` (`flags=0` ou `/proc/self/fd/<fd>` com `AT_SYMLINK_FOLLOW`, nunca `AT_SYMLINK_NOFOLLOW`); removida exclusão por padrão de nome em `BootReconcileApply` exigindo correspondência exata com `staging_tmp_path` + `(staging_tmp_dev, staging_tmp_ino)` persistidos; checkbox conjunto de Segurança/VSDD desmarcado (`[ ]`, `G1`) até pareceres finais. | `REQ5`, `REQ11–13`, `§3.1`, `§5`, `§7` |
| **Bloq. 1 rev. 5 (`S1` Entropia, Política, Pares e `ManagedBackend`)** | Exigida geração CSPRNG + checagem programática (`>= 32` chars, `distinct_chars >= 10`, Shannon `H >= 3.0` / `>= 3.2` hex, sem padrões fracos) para `MAI_API_TOKEN`; política `is_strong_network_password` (`>= 12` chars, denylist, `distinct_chars >= 5`, sem username/padrões); proibição fail-closed de pares OPDS×Admin coincidentes no boot; `/auth/login` desabilitado (`401` + `no-store`) em `ManagedBackend` sem senha forte explícita. | `REQ14`, `REQ16` |
| **Bloq. 4 rev. 5 (`REQ11–13` Escritores, Inode, Temporários e `is_network_profile`)** | Imposta fronteira de escritores (`mode & 0o002 == 0` nos diretórios autorizados e `OperationLock`/`flock`); verificação de identidade `(st_dev, st_ino)` do descritor `openat2`/`fstat` até `renameat2`/`unlinkat` (abortando com `unexpected_concurrent_inode_change`); limpeza apenas de temporários verificáveis (`.{dst}.mai.tmp.{manifest_id}.{op_id}.{uuid}` / `staging_tmp_path`); proibição de `MAI_ALLOW_UNRESTRICTED_DELETE_DISK` aplicada a todo `is_network_profile` (inclusive `MAI_BEHIND_TLS_PROXY=1`). | `REQ5`, `REQ11`, `REQ12`, `REQ13` |
| **R1/R2 (`Organizer.tla` rev.2)** | `overwritten'` instrumentado via `WillOverwrite` + `DiskTransitionNoOverwrite`; `DisplaceDstToKeepFs` e `CommitDisplacedDb` separados permitindo `Crash` intermediário (`NotCrashBetweenDisplaceFsAndDb` alcançável); plano passo a passo de `model_code_correspondence` e limites explícitos na spec. | `REQ11`, `§3.2`, `§6` |
| **Bloq. 1 (`S1` Credenciais & Matriz)** | Nomes exatos `MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD` (nunca `MAI_PASSWORD`); credencial dedicada OPDS `MAI_OPDS_USERNAME`/`MAI_OPDS_PASSWORD` restrita a `/opds/*`; rejeição fail-closed de `"mai"`, vazia ou `MAI_API_TOKEN < 32` chars em rede; matriz Rota×Credencial e alinhamento `ManagedBackend`/`BackendClient`. | `REQ12`, `REQ14`, `REQ15`, `REQ16` |
| **Bloq. 2 (`S1` Transporte & Listener)** | Classificação loopback somente quando **todos** os `SocketAddr` ligados são `is_loopback()`; exige HTTPS/WSS via proxy confiável (`MAI_BEHIND_TLS_PROXY=1` aplica perfil não-loopback mesmo com socket em `127.0.0.1`) ou flag explícita de bridge privada (`MAI_ALLOW_INSECURE_PRIVATE_NETWORK_HTTP=1`). | `REQ14`, `REQ15`, `REQ16` |
| **Bloq. 3 (`O2` Redação Default)** | Redação **ligada por padrão** em rede em **toda** a API (`/books*`, `/review-pending`, `/system/config`, `/organize/*`, `/files/attach`, `/import/*`, `/tasks*` e `disk_errors`), expondo no máximo `file_id`/`basename`; `?redact_paths=true` só reforça; paths completos apenas em loopback ou `MAI_EXPOSE_FULL_PATHS=1`. | `REQ12`, `REQ13`, `REQ14`, `REQ15` |
| **Bloq. 4 (`REQ11–13` Raízes & `openat`)** | Raízes de origem e destino controladas pelo operador (nunca `manifest.root`/`paths` do cliente); revalidação no `apply`/`rollback`/boot; traversal ancorado em `DirFd` sem symlinks (`openat2 RESOLVE_NO_SYMLINKS` / `O_NOFOLLOW`) eliminando TOCTOU; `/files/attach` DB-only preservado. | `REQ11`, `REQ12`, `REQ13` |
| **Bloq. 5 (`REQ10/14` Browser/WS & Hardening)** | Validação auth + `Host` + `Origin` antes do upgrade WS; proibido `?token=`; CORS `deny-all` (`MAI_CORS_ORIGINS`); `Host`/`Origin` estritos em loopback; streaming limits sem `Content-Length` + cleanup RAII; DTO whitelist `/system/config`; redação em logs + códigos em `result_json`; `test-failpoints` fora de release. | `REQ10`, `REQ12`, `REQ13`, `REQ14` |
| **Bloqueio A (FTS5 Python+Rust)** | Opção (a): Fatia 1 atualiza também `db/schema.sql`, `src/mai/db/init.py` e `src/mai/db/indexer.py` para `content='', contentless_delete=1`, triggers `trg_search_{insert,update,delete}` com `DELETE FROM search WHERE rowid=OLD.id`, `DELETE_SQL` corrigido e `.venv/bin/pytest -q` verde. | `REQ5`, `§3.1`, `§5` |
| **Bloqueio B (Backup online)** | Obrigatória API online (`rusqlite::backup::Backup` / `sqlite3.Connection.backup`) + `PRAGMA integrity_check == "ok"`, abortando a migração em qualquer falha antes de tocar no banco original. | `REQ5`, `§3.3` |
| **P1 (REQ3 Namer)** | Chaves desconhecidas e `{{`/`}}` como endurecimento deliberado (`TemplateError`); metadados como `".."` passam por `slugify -> "sem_nome"` sem erro; apenas segmentos literais `.`/`..` ou `/` no template falham. | `REQ3` |
| **P2 (F1 `Organizer.tla`)** | `INV_ORGANIZER_NO_FILE_LOSS` enunciada sem exceção `op_status # "failed"`, sob hipótese explícita de ausência de deleção externa concorrente. | `§3.2` |
| **P3 (REQ11 `.mai.keep`/`.mai.tmp`)** | Colunas `displaced_file_id` e `displaced_keep_path` gravadas antes de mover destino existente; limpeza explícita de `.mai.tmp.*` nos 4 casos de reconciliação de boot. | `REQ11`, `§3.2` |
| **P4 (REQ10/11 workers simultâneos)** | Proibidos workers Python em background simultâneos a workers Rust no mesmo banco durante Fatias 1–3 (convivência restrita a leitura/CRUD ou bancos de teste isolados). | `REQ6`, `REQ10` |
| **P5 (REQ14/16 bind efetivo e Qt)** | Checagem baseada no bind efetivo (`MAI_API_HOST`/socket); `BackendClient` no `docker-compose.yml` (`api:8000`) autentica via `MAI_API_TOKEN` ou `/auth/login` (`MAI_ADMIN_USERNAME`/`MAI_ADMIN_PASSWORD`). | `REQ14`, `REQ15` |
| **O1 / O2 (Stats, 404, Env, Leitura)** | Corrigido `LibraryStats` para 27 campos, explicitado JSON de `CountStat`/`YearStat`, `404` em `parent_id` inexistente, `MAI_LIBRARY_DIR` em `REQ15`, e encaminhamento de `O2` (`GET /books` / `GET /opds/catalog` fora de loopback) ao `Security & Privacy Reviewer`. | `REQ14`, `REQ15`, `§7` |
| **1 (FTS5 contentless)** | Adotado `content='', contentless_delete=1`, remoção de `trg_search_update` com `'delete'` NULL, `DELETE FROM search WHERE rowid=?` + `INSERT` transacional, `SELECT DISTINCT`, backup + rebuild automático ao abrir DB legado e teste "renomear -> termo antigo some". | `REQ5`, `REQ6` |
| **2 (ISBN-10 e ASCII)** | Corrigido vetor `"123456789X"` (válido -> `9781234567897`) vs `"1234567890"` e `"12X4567890"` (inválidos); exigido `is_ascii_digit()` e validação estrita de checksum mod 11 registrada como endurecimento de contrato. | `REQ1` |
| **3 (Scoring `rapidfuzz`)** | Especificado port fiel de `WRatio`/`token_sort_ratio` (`rapidfuzz 3.14.6`) sem pré-processamento implícito, calibrado contra corpus golden `>= 100` pares (`<= 1e-4`), sort estável, 1º ISBN válido e fila `[0.65, 0.85)`. | `REQ2` |
| **4 (Namer/Templates)** | Gramática fechada para `{chave}` + rejeição de `:`, `!`, `{0}`, `{{` e chaves abertas; regra única `.`/`..` -> `sem_nome` no `slugify` + rejeição em `render_destination`; `series` vazio; truncamento `<= 255` bytes UTF-8; vetores Python. | `REQ3` |
| **5 (Proteção DB real)** | Proibição de testes tocarem `var/data/mai.db`; backup `<db>.bak.<ts>` antes de WAL/migração em produção; coexistência multi-processo declarada (`busy_timeout=5000` + retry limitado sem perda em 5 s). | `REQ5`, `REQ6` |
| **6 (Numeração e F1 prazo)** | Corrigido para `REQ1..REQ16`; modelos F1 (`Organizer.tla`, `TaskQueue.tla`) marcados para execução com `TLC 2.19` no início da Fatia 3 (antes de `mai-runtime`), desbloqueando Fatia 1. | `§1.2`, `§3.1` |
| **7 (Escopo formal F1)** | Enunciadas propriedades sobre estados reais de tabela, fixadas constantes (`N_ops=3`, `N_tasks=3`, `Workers=2`, `MaxRetries=2`, `MaxCrashes=2`), fairness, vacuidade, mutação negativa isolada e correspondência modelo–código. | `§3.2`, `§6` |
| **8 (Contrato caixa-preta)** | Substituído `pytest` in-process por bateria caixa-preta (`tests/contract/`) via `httpx`/`websockets` com snapshots Python, `MAI_*_BASE_URL` de teste, failpoints e classificação explícita dos testes atuais. | `REQ12` |
| **9 (Crash Organizer)** | Adicionado status `moving` gravado antes de mover e `rolling_back`, commit por op e reconciliação idempotente no boot para os 4 casos (`src`/`dst` ausente/presente). | `REQ11` |
| **10 (Colisão de destino)** | `preview` detecta `dst` duplicado no manifesto (`skipped`); arquivo catalogado movido para `.mai.keep.{id}` tem `file.path` atualizado e restaurado no `rollback`; troca final sem overwrite (`renameat2(RENAME_NOREPLACE)` / `hard_link`+`unlink`). | `REQ11` |
| **11 (Contenção pós-preview)** | Revalidação de contenção em `root` no `apply` e no `rollback` sem seguir symlinks (`O_NOFOLLOW`/travessia segura). | `REQ11` |
| **12 (Concorrência fora lock)** | Lock exclusivo compartilhado entre `organize` e `ingest`/`upload`/`watcher`, além de bloqueio inter-processo via `flock`. | `REQ11`, `REQ9` |
| **13 (Dono TaskQueue e liveness)** | `flock` de instância (`<db_dir>/.mai-worker.lock`), reivindicação atômica `UPDATE ... WHERE status='pending' RETURNING ...`, e coluna aditiva `attempts` com limite `MAI_TASK_MAX_ATTEMPTS`. | `REQ10` |
| **14 (Contratos Qt)** | Tabela completa `método Qt -> rota -> campos -> respostas -> status codes`, incluindo `edition.created_at`, `file.ext`, skip de IDs ausentes em lote e `422` para `rating`/`read_status` inválidos. | `REQ14` |
| **15 (`delete_disk` atômico)** | Commit no DB primeiro e `unlinkat` depois via `DirFd` ancorado dentro das raízes autorizadas (na rev. 5, qualquer flag irrestrita é proibida/ignorada em rede). | `REQ12`, `REQ14` |
| **16 (Superfície não-loopback)** | Auth obrigatória (Basic/Bearer) em `/system/config`, `WS /ws/status` e rotas mutáveis/destrutivas quando bind não for loopback; encaminhamento ao `Security & Privacy Reviewer`. | `REQ14`, `REQ16` |
| **Opcionais pertinentes** | Incorporados: `.strip("._")` + `uuid4_` e regra única de SHA-256 duplicado no upload (`REQ13`), extensões `MAI_*` (`REQ15`), `MAI_PROVIDER_TIMEOUT` (`REQ8`), eventos `notify` (`REQ9`), payload `/ws/status` (`REQ10`), regra de restauração do watcher (`REQ11`), baseline `beta_pack/` (`REQ7`), `theme.py`/`app.py` + `poppler-utils`/`tesseract` (`REQ16`) e decisão implícita da seq. 321–322. | `REQ7..REQ16` |

- **Base das decisões de arquitetura/escopo:** a adoção do corte `mai_qt` via HTTP/WS, PDF via Rust puro + fallback CLI e preservação do working tree atual decorre da aprovação do usuário (`"Ok, agora comece a migracao"`, seq. 322) sobre as três opções recomendadas pelo Development Lead (seq. 321).

---

## 5. Implement & Test — Checklist de Execução

- [x] **Fatia 1:** `db/schema.sql`, `src/mai/db/{init,indexer}.py`, `mai-core` e `mai-db` aprovados (`REQ1..REQ6`).
- [x] **Fatia 2:** `mai-extract` e `mai-providers` aprovados (`REQ7..REQ8`, candidato `829e0c4a…0fccfec`).
- [x] **Modelos F1 Fatia 3 (`VSDD Reviewer` seq. 667/703):** `docs/specs/tla/Organizer.{tla,cfg}` (revisão 2, R1/R2) e `TaskQueue.{tla,cfg}` aprovados em `VERIFIED_MODEL_BOUNDED` nos limites declarados.
- [ ] **Aprovação Conjunta Pré-Fatia 3 (Revisão 8):** `4a` e `G1` encerrados na rev. 7 (seq. 726–727); fechamento final de `4b` (`staging_tmp_path`/`dev`/`ino` obrigatoriamente não nulos e idênticos antes de `unlinkat`) aguardando parecer final favorável do `Security & Privacy Reviewer` antes de iniciar a implementação da Fatia 3.
- [ ] **Fatia 3 (Implementação):** Implementar `mai-runtime`, `mai-api`, `mai-cli`, rodar harness determinístico de correspondência modelo–código (`test-failpoints`) e bateria caixa-preta `tests/contract/` (`REQ9..REQ15`).
- [ ] **Fatia 4:** Desacoplar `src/mai_qt/` (`REQ16`: `services.py`, `backend_runner.py`, `app.py`, `theme.py`, `settings_page.py`, com `MAI_API_TOKEN` no `ManagedBackend` e auth/redação no `BackendClient`), atualizar `Dockerfile`, `docker-compose.yml`, `scripts/build_executable.sh` e `packaging/mai.spec`; rodar checagem final (`cargo test`, `pytest -q`, `ruff check .`, build container/pacote) e submeter ao `VSDD Reviewer` + `Security & Privacy Reviewer`.

---

## 6. Verify — Registro de Propriedades Formais F1 (TLC 2.19)

```yaml
requirement: REQ11
property: TypeOK, NoOverwrite, DiskTransitionNoOverwrite, NoLostBookFile, ManifestConsistency, UniquePaths, WatcherRestored, EventualBatchCompletion
level: F1
artifact_revision: docs/specs/tla/Organizer.tla + Organizer.cfg (revisao 2 — verificada na rev. 5, inalterada nas rev. 6, 7 e 8)
tool_and_version: TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)
command: "/home/marcusvinicus/.local/bin/tlc -workers 1 -metadir <tmp> -config Organizer.cfg Organizer.tla"
scope_and_assumptions: "Ops={1,2}, Books={b1,b2,b3} (colisao catalogada em dst1), MaxCrashes=2; limites: IngestIdleStep apenas stuttering sem lock_holder='ingest', watcher_saved=TRUE inicial, EventualBatchCompletion sobre primeiro estado terminal; sem delecao externa"
observed_result: "Model checking completed. No error has been found. 702 states generated, 419 distinct states found, 0 states left on queue, depth 22, exit 0."
status: VERIFIED
evidence_class: "VERIFIED_MODEL_BOUNDED (Ops=2, Books=3, MaxCrashes=2)"
evidence: "Saida direta do TLC 2.19; anti-vacuidade confirmada: NotApplied=254 distinct (prof. 11), NotRolledBack=323 distinct (prof. 13), NotFailed=70 distinct (prof. 7), NotCrashBetweenDisplaceFsAndDb=17 distinct (prof. 5: DisplaceDstToKeepFs -> Crash)"
model_code_correspondence: "pendente (plano passo a passo em §3.2 aguardando implementacao de mai-runtime/src/organizer.rs na Fatia 3 + harness test-failpoints)"
negative_check: "Mutacao em /tmp removendo disk[DstPath(o)]='NONE' em MoveDirect -> (1) cfg completo: Invariant NoOverwrite violated (9 generated, 7 distinct, depth 4, RC=12); (2) NoOverwrite isolado (-deadlock): Invariant NoOverwrite violated (9 generated, 7 distinct, depth 4, RC=12); (3) DiskTransitionNoOverwrite isolada (-deadlock): Action property DiskTransitionNoOverwrite violated (9 generated, 7 distinct, depth 4, RC=13)"
```

```yaml
requirement: REQ10
property: TypeOK, NoDoubleClaim, BoundedAttempts, BootRecoverySafety, TerminalStability, EventuallyAllTerminal
level: F1
artifact_revision: docs/specs/tla/TaskQueue.tla + TaskQueue.cfg (revisao 4 — inalterado nas revisoes 5, 6, 7 e 8)
tool_and_version: TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)
command: "/home/marcusvinicus/.local/bin/tlc -workers auto -metadir <tmp> -config TaskQueue.cfg TaskQueue.tla"
scope_and_assumptions: "NumTasks=3, Workers={w1,w2}, Procs={p1,p2}, MAX_ATTEMPTS=2, MaxCrashes=3"
observed_result: "Model checking completed. No error has been found. 50425 states generated, 16602 distinct states found, 0 states left on queue, depth 24, exit 0."
status: VERIFIED
evidence_class: "VERIFIED_MODEL_BOUNDED (NumTasks=3, Workers=2, Procs=2, MAX_ATTEMPTS=2, MaxCrashes=3)"
evidence: "Saida direta do TLC 2.19; anti-vacuidade confirmada (NotAllDone=588 distinct, NotBootFailed=4757 distinct violados)"
model_code_correspondence: "pendente (aguardando implementacao de mai-runtime/src/queue.rs na Fatia 3 + teste multi-instancia/reboot)"
negative_check: "Mutacao A (/tmp): ClaimTask sem status='pending' -> Invariant NoDoubleClaim is violated (63 states, 39 distinct). Mutacao B (/tmp): BootRecover ignorando MAX_ATTEMPTS -> Invariant BoundedAttempts is violated (23735 states, 8279 distinct)"
```

---

## 7. Converge — Critérios de Conclusão da Migração

A migração só pode ser declarada concluída quando **todos** os critérios abaixo forem atendidos:
1. Revisão conjunta de `VSDD Reviewer` + `Security & Privacy Reviewer` aprovando a revisão 8 (`S1` entropia/política/modo gerenciado, `O2`, raízes/fronteira efetiva de escritores `verify_trusted_dir`/inode/temporários comprovados com `staging_tmp_path`/`dev`/`ino` não nulos, WS/browser e modelos F1 `Organizer.tla` rev.2 / `TaskQueue.tla`) antes da implementação da Fatia 3, e inspeção final do candidato encerrada.
2. `cargo test --workspace` verde sem skips nos requisitos `REQ1..REQ15`.
3. Correspondência modelo–código (`model_code_correspondence`) dos modelos F1 (`Organizer.tla`, `TaskQueue.tla`) verificada com harness determinístico de falhas injetadas (`test-failpoints`) na Fatia 3.
4. Bateria caixa-preta `tests/contract/` e suíte `pytest -q` (incluindo testes Qt offscreen contra `mai-api` Rust) passando integralmente, com zero imports residuais `mai.*` em `src/mai_qt/`.
5. Revisão de segurança (`Security & Privacy Reviewer`) concluída para `S1` (classificação real de listener, credenciais fortes fail-closed, matriz rota×credencial, transporte TLS/WSS), `O2` (redação default em rede em toda API), raízes autorizadas + `openat`/`openat2` sem symlinks, fronteira `Host`/`Origin`/CORS/WS, upload streaming e logs/`result_json` sanitizados.
