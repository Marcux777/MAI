PRAGMA foreign_keys = ON;

-- Obras e edições
CREATE TABLE IF NOT EXISTS work (
  id           INTEGER PRIMARY KEY,
  title        TEXT NOT NULL,
  sort_title   TEXT,
  language     TEXT,
  description  TEXT,
  created_at   TEXT DEFAULT CURRENT_TIMESTAMP,
  updated_at   TEXT
);

-- As colunas de `item_type` em diante são o registro bibliográfico em CSL (decisao-csl). Acervos antigos ganham
-- estas colunas e os índices em `ensure_additive_columns`, com o mesmo texto.
CREATE TABLE IF NOT EXISTS edition (
  id           INTEGER PRIMARY KEY,
  work_id      INTEGER NOT NULL REFERENCES work(id) ON DELETE CASCADE,
  title        TEXT,
  subtitle     TEXT,
  publisher    TEXT,
  pub_year     INTEGER,
  pages        INTEGER,
  format       TEXT,
  language     TEXT,
  cover_path   TEXT,
  cover_url    TEXT,
  rating       REAL CHECK (rating IS NULL OR (rating >= 0 AND rating <= 5)),
  read_status  TEXT NOT NULL DEFAULT 'unread' CHECK (read_status IN ('unread', 'read')),
  created_at   TEXT DEFAULT CURRENT_TIMESTAMP,
  updated_at   TEXT,
  item_type    TEXT NOT NULL DEFAULT 'book' CHECK (item_type IN (
    'article', 'article-journal', 'article-magazine', 'article-newspaper', 'bill', 'book', 'broadcast',
    'chapter', 'classic', 'collection', 'dataset', 'document', 'entry', 'entry-dictionary',
    'entry-encyclopedia', 'event', 'figure', 'graphic', 'hearing', 'interview', 'legal_case', 'legislation',
    'manuscript', 'map', 'motion_picture', 'musical_score', 'pamphlet', 'paper-conference', 'patent',
    'performance', 'periodical', 'personal_communication', 'post', 'post-weblog', 'regulation', 'report',
    'review', 'review-book', 'software', 'song', 'speech', 'standard', 'thesis', 'treaty', 'webpage'
  )),
  csl_json     TEXT CHECK (csl_json IS NULL OR (length(csl_json) <= 65536 AND json_valid(csl_json) AND json_type(csl_json) = 'object')),
  container_title TEXT,
  issued       TEXT CHECK (issued IS NULL OR issued GLOB '[0-9][0-9][0-9][0-9]' OR issued GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]'
                 OR issued GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
  volume       TEXT,
  issue        TEXT,
  page         TEXT,
  citation_key TEXT CHECK (citation_key IS NULL OR citation_key <> '')
);

-- Autores e relacionamento N:N
CREATE TABLE IF NOT EXISTS author (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL,
  sort_name  TEXT
);

-- Identificadores externos de autores (MusicBrainz/etc)
CREATE TABLE IF NOT EXISTS author_identifier (
  id         INTEGER PRIMARY KEY,
  author_id  INTEGER NOT NULL REFERENCES author(id) ON DELETE CASCADE,
  scheme     TEXT NOT NULL,
  value      TEXT NOT NULL,
  UNIQUE (scheme, value)
);

CREATE TABLE IF NOT EXISTS work_author (
  work_id    INTEGER NOT NULL REFERENCES work(id) ON DELETE CASCADE,
  author_id  INTEGER NOT NULL REFERENCES author(id) ON DELETE CASCADE,
  role       TEXT DEFAULT 'author',
  PRIMARY KEY (work_id, author_id, role)
);

-- Identificadores externos (ISBN/OCLC/etc)
CREATE TABLE IF NOT EXISTS identifier (
  id          INTEGER PRIMARY KEY,
  edition_id  INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  scheme      TEXT NOT NULL,
  value       TEXT NOT NULL,
  UNIQUE (scheme, value)
);

-- Arquivos físicos monitorados
CREATE TABLE IF NOT EXISTS file (
  id          INTEGER PRIMARY KEY,
  edition_id  INTEGER REFERENCES edition(id) ON DELETE SET NULL,
  path        TEXT NOT NULL UNIQUE,
  ext         TEXT,
  size_bytes  INTEGER,
  sha256      TEXT UNIQUE,
  mime        TEXT,
  drm         INTEGER DEFAULT 0,
  added_at    TEXT DEFAULT CURRENT_TIMESTAMP,
  last_seen   TEXT
);

-- Ausência de linha preserva o tratamento de importações anteriores.
CREATE TABLE IF NOT EXISTS file_origin (
  file_id INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('linked','copy','inbox','download')),
  host TEXT CHECK (host IS NULL OR (kind = 'download' AND length(host) <= 253))
);

-- Cache bruto dos provedores
CREATE TABLE IF NOT EXISTS provider_hit (
  id          INTEGER PRIMARY KEY,
  provider    TEXT NOT NULL,
  remote_id   TEXT,
  edition_id  INTEGER REFERENCES edition(id) ON DELETE SET NULL,
  payload_json TEXT NOT NULL,
  score       REAL,
  fetched_at  TEXT DEFAULT CURRENT_TIMESTAMP,
  UNIQUE(provider, remote_id)
);

-- Ratings externos (ex.: Open Library, Google Books)
CREATE TABLE IF NOT EXISTS external_rating (
  id         INTEGER PRIMARY KEY,
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  source     TEXT NOT NULL,
  average    REAL,
  count      INTEGER,
  scale      REAL,
  url        TEXT,
  fetched_at TEXT DEFAULT CURRENT_TIMESTAMP,
  UNIQUE (edition_id, source)
);

CREATE INDEX IF NOT EXISTS idx_external_rating_edition ON external_rating(edition_id);

-- Leituras de cada edição (RF-EST-03/04). Uma linha por leitura; releituras ganham um número
-- maior (RN-04). O status do livro é o da leitura mais recente (RN-02). Sem leitura, o livro é
-- "want_to_read". Aditivo: a coluna antiga edition.read_status continua, só deixa de ser a fonte.
CREATE TABLE IF NOT EXISTS reading (
  id              INTEGER PRIMARY KEY,
  edition_id      INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  number          INTEGER NOT NULL DEFAULT 1 CHECK (number >= 1),
  status          TEXT NOT NULL CHECK (status IN ('want_to_read', 'reading', 'read', 'paused', 'abandoned')),
  started_on      TEXT,
  finished_on     TEXT,
  stopped_at_page INTEGER CHECK (stopped_at_page IS NULL OR stopped_at_page >= 1),
  created_at      TEXT DEFAULT CURRENT_TIMESTAMP,
  updated_at      TEXT,
  current_page INTEGER CHECK (current_page IS NULL OR (typeof(current_page) = 'integer' AND current_page >= 0 AND current_page <= 2147483647)),
  progress_percentage INTEGER CHECK (progress_percentage IS NULL OR (typeof(progress_percentage) = 'integer' AND progress_percentage >= 0 AND progress_percentage <= 100)),
  CHECK (current_page IS NULL OR progress_percentage IS NULL),
  UNIQUE (edition_id, number)
);

CREATE INDEX IF NOT EXISTS idx_reading_edition ON reading(edition_id);

-- A nota acompanha a leitura, inclusive quando duas edições são mescladas.
CREATE TABLE IF NOT EXISTS reading_rating (
  reading_id INTEGER PRIMARY KEY REFERENCES reading(id) ON DELETE CASCADE,
  rating REAL NOT NULL CHECK (rating BETWEEN 0 AND 5)
);

-- Sessões pertencem a uma leitura específica, inclusive depois de mudar o status.
CREATE TABLE IF NOT EXISTS reading_session (
  id               INTEGER PRIMARY KEY,
  reading_id       INTEGER NOT NULL REFERENCES reading(id) ON DELETE CASCADE,
  session_date     TEXT NOT NULL,
  start_page       INTEGER NOT NULL CHECK (typeof(start_page) = 'integer' AND start_page >= 0),
  end_page         INTEGER NOT NULL CHECK (typeof(end_page) = 'integer' AND end_page >= start_page),
  duration_seconds INTEGER NOT NULL CHECK (typeof(duration_seconds) = 'integer' AND duration_seconds > 0)
);

CREATE INDEX IF NOT EXISTS idx_reading_session_reading_date ON reading_session(reading_id, session_date, id);

-- Séries e participação das obras
CREATE TABLE IF NOT EXISTS series (
  id    INTEGER PRIMARY KEY,
  name  TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS series_entry (
  series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
  work_id   INTEGER NOT NULL REFERENCES work(id) ON DELETE CASCADE,
  position  REAL,
  PRIMARY KEY (series_id, work_id)
);

-- Tags
CREATE TABLE IF NOT EXISTS tag (
  id   INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS book_tag (
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  tag_id     INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
  PRIMARY KEY (edition_id, tag_id)
);

-- Coleções/pastas (hierárquicas, estilo Zotero)
CREATE TABLE IF NOT EXISTS collection (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL,
  parent_id  INTEGER REFERENCES collection(id) ON DELETE CASCADE,
  created_at TEXT DEFAULT CURRENT_TIMESTAMP,
  updated_at TEXT,
  description TEXT CHECK (description IS NULL OR length(description) <= 500)
);

CREATE INDEX IF NOT EXISTS idx_collection_parent ON collection(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_collection_sibling_name ON collection(parent_id, name);

CREATE TABLE IF NOT EXISTS collection_item (
  collection_id INTEGER NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
  edition_id    INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  added_at      TEXT DEFAULT CURRENT_TIMESTAMP,
  PRIMARY KEY (collection_id, edition_id)
);

CREATE INDEX IF NOT EXISTS idx_collection_item_edition ON collection_item(edition_id);

-- Assuntos da estante, separados das etiquetas das edições (docs/specs/estantes-mcp.md).
CREATE TABLE IF NOT EXISTS collection_tag (
  collection_id INTEGER NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
  name          TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 60),
  PRIMARY KEY (collection_id, name)
);

-- Tasks (assíncronas, filas, etc.)
CREATE TABLE IF NOT EXISTS task (
  id          INTEGER PRIMARY KEY,
  kind        TEXT NOT NULL,
  payload_json TEXT,
  status      TEXT NOT NULL DEFAULT 'pending',
  result_json TEXT,
  created_at  TEXT DEFAULT CURRENT_TIMESTAMP,
  started_at  TEXT,
  finished_at TEXT
);

-- Full-text search (FTS5) para catálogo
CREATE VIRTUAL TABLE IF NOT EXISTS search
USING fts5(
  title,
  authors,
  series,
  publisher,
  tags,
  content='',
  contentless_delete=1,
  tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS search_config (
  key   TEXT PRIMARY KEY,
  value TEXT
);

-- View para popular FTS
CREATE VIEW IF NOT EXISTS vw_edition_search AS
SELECT
  e.id AS edition_id,
  COALESCE(e.title, w.title) AS title,
  (SELECT GROUP_CONCAT(a.name, ', ')
     FROM work_author wa
     JOIN author a ON a.id = wa.author_id
    WHERE wa.work_id = w.id) AS authors,
  (SELECT GROUP_CONCAT(s.name, ', ')
     FROM series_entry se
     JOIN series s ON s.id = se.series_id
    WHERE se.work_id = w.id) AS series,
  e.publisher,
  (SELECT GROUP_CONCAT(t.name, ', ')
     FROM book_tag bt
     JOIN tag t ON t.id = bt.tag_id
    WHERE bt.edition_id = e.id) AS tags
FROM edition e
JOIN work w ON w.id = e.work_id;

-- Trigger para manter FTS sincronizado
CREATE TRIGGER IF NOT EXISTS trg_search_insert
AFTER INSERT ON edition BEGIN
  INSERT INTO search(rowid, title, authors, series, publisher, tags)
  SELECT NEW.id, title, authors, series, publisher, tags
    FROM vw_edition_search
   WHERE edition_id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_search_update
AFTER UPDATE ON edition BEGIN
  DELETE FROM search WHERE rowid = OLD.id;
  INSERT INTO search(rowid, title, authors, series, publisher, tags)
  SELECT NEW.id, title, authors, series, publisher, tags
    FROM vw_edition_search
   WHERE edition_id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_search_delete
AFTER DELETE ON edition BEGIN
  DELETE FROM search WHERE rowid = OLD.id;
END;

-- Resultados de identificação / métricas
CREATE TABLE IF NOT EXISTS identify_result (
  edition_id INTEGER PRIMARY KEY REFERENCES edition(id) ON DELETE CASCADE,
  auto_accepted INTEGER NOT NULL,
  chosen_provider TEXT,
  top_score REAL NOT NULL,
  candidates_json TEXT NOT NULL,
  created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS match_event (
  id INTEGER PRIMARY KEY,
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  stage TEXT NOT NULL,
  provider TEXT NOT NULL,
  candidate_rank INTEGER NOT NULL,
  score REAL NOT NULL,
  accepted INTEGER NOT NULL,
  created_at TEXT DEFAULT CURRENT_TIMESTAMP
);

-- Manifesto de organização de arquivos
CREATE TABLE IF NOT EXISTS organize_manifest (
  id INTEGER PRIMARY KEY,
  created_at TEXT DEFAULT CURRENT_TIMESTAMP,
  template TEXT NOT NULL,
  root TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'preview',
  watcher_state TEXT,
  notes TEXT
);

CREATE TABLE IF NOT EXISTS organize_op (
  id INTEGER PRIMARY KEY,
  manifest_id INTEGER NOT NULL REFERENCES organize_manifest(id) ON DELETE CASCADE,
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  src_path TEXT NOT NULL,
  dst_path TEXT NOT NULL,
  reason TEXT,
  status TEXT NOT NULL DEFAULT 'planned',
  error TEXT,
  src_sha256 TEXT,
  dst_sha256 TEXT,
  displaced_file_id INTEGER,
  displaced_keep_path TEXT,
  staging_tmp_path TEXT,
  staging_tmp_dev INTEGER,
  staging_tmp_ino INTEGER
);

CREATE INDEX IF NOT EXISTS idx_match_event_edition ON match_event(edition_id);
CREATE INDEX IF NOT EXISTS idx_org_manifest_status ON organize_manifest(status);
CREATE INDEX IF NOT EXISTS idx_org_op_manifest ON organize_op(manifest_id);
CREATE INDEX IF NOT EXISTS idx_org_op_status ON organize_op(status);

-- Notas privadas da edição. Um corpo importado pode conter marcação e nunca é executado.
CREATE TABLE IF NOT EXISTS reference_note (
  id INTEGER PRIMARY KEY,
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  body TEXT NOT NULL CHECK(length(body) BETWEEN 1 AND 65536),
  origin TEXT NOT NULL CHECK(origin IN ('zotero','user','agent')),
  created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_reference_note_edition ON reference_note(edition_id);

-- Índice local de anexos, preenchido apenas por ação explícita.
CREATE TABLE IF NOT EXISTS text_index (
  file_id INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE,
  stamp TEXT NOT NULL,
  first_page INTEGER NOT NULL,
  units INTEGER NOT NULL,
  blank INTEGER NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS page_fts USING fts5(
  body, file_id UNINDEXED, unit UNINDEXED,
  tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS trg_drop_pages AFTER DELETE ON text_index BEGIN
  DELETE FROM page_fts WHERE rowid>=OLD.first_page AND rowid<OLD.first_page+OLD.units AND file_id=OLD.file_id;
END;
CREATE TRIGGER IF NOT EXISTS trg_invalidate_pages AFTER UPDATE OF edition_id,sha256,drm,ext,path ON file
WHEN NEW.edition_id IS NOT OLD.edition_id OR NEW.sha256 IS NOT OLD.sha256
  OR NEW.drm IS NOT OLD.drm OR NEW.ext IS NOT OLD.ext OR NEW.path IS NOT OLD.path
BEGIN
  DELETE FROM text_index WHERE file_id=OLD.id;
END;
CREATE TABLE IF NOT EXISTS saved_query (
  name TEXT PRIMARY KEY,
  filters TEXT NOT NULL CHECK(json_valid(filters))
);

CREATE TABLE IF NOT EXISTS reader_state (
  file_id INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 5000)
);
CREATE TABLE IF NOT EXISTS reader_mark (
  file_id INTEGER NOT NULL REFERENCES reader_state(file_id) ON DELETE CASCADE,
  unit INTEGER NOT NULL CHECK(unit BETWEEN 1 AND 5000),
  PRIMARY KEY(file_id,unit)
);
CREATE TRIGGER IF NOT EXISTS trg_reader_identity AFTER UPDATE OF edition_id,sha256,drm,ext ON file
WHEN NEW.edition_id IS NOT OLD.edition_id OR NEW.sha256 IS NOT OLD.sha256
  OR NEW.drm IS NOT OLD.drm OR NEW.ext IS NOT OLD.ext
BEGIN
  DELETE FROM reader_state WHERE file_id=OLD.id;
END;

CREATE TABLE IF NOT EXISTS annotation (
  id TEXT PRIMARY KEY NOT NULL,
  edition_id INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  file_id INTEGER NOT NULL,
  sha TEXT NOT NULL,
  unit INTEGER NOT NULL CHECK(unit BETWEEN 1 AND 5000),
  start_byte INTEGER NOT NULL CHECK(start_byte>=0),
  quote TEXT NOT NULL CHECK(length(quote) BETWEEN 1 AND 2000),
  color TEXT NOT NULL CHECK(color IN ('yellow','blue','green','pink')),
  field TEXT NOT NULL,
  comment TEXT NOT NULL CHECK(length(comment)<=4000),
  creator TEXT NOT NULL CHECK(creator IN ('user','agent')),
  analyst TEXT NOT NULL CHECK(analyst IN ('user','agent')),
  revision INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_annotation_edition ON annotation(edition_id,file_id,unit,start_byte);

CREATE TABLE IF NOT EXISTS trash (
  edition_id INTEGER PRIMARY KEY REFERENCES edition(id) ON DELETE CASCADE,
  ticket TEXT NOT NULL UNIQUE,
  removed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE VIEW IF NOT EXISTS active_edition AS
SELECT * FROM edition WHERE id NOT IN (SELECT edition_id FROM trash);

-- A origem da relação é a edição da evidência.
CREATE TABLE IF NOT EXISTS citation_edge (
  note_id TEXT NOT NULL REFERENCES annotation(id) ON DELETE CASCADE,
  target INTEGER NOT NULL REFERENCES edition(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('cita','contesta','usa','melhora','reproduz')),
  origin TEXT NOT NULL CHECK(origin IN ('user','agent')),
  PRIMARY KEY(note_id,target,kind)
);
CREATE INDEX IF NOT EXISTS idx_citation_target ON citation_edge(target);

CREATE TABLE IF NOT EXISTS group_note_page (
  note_id INTEGER PRIMARY KEY REFERENCES reference_note(id) ON DELETE CASCADE,
  page INTEGER NOT NULL CHECK(page BETWEEN 1 AND 5000)
);
