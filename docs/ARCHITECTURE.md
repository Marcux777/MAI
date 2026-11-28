# Arquitetura

O MAI é um gerenciador **local-first**: o estado do produto vive em SQLite (com FTS5) e os componentes (API e CLIs) operam sobre esse banco local.

## Visão geral (subsistemas)

- **Ingestão**: varre diretórios ou recebe upload via API; calcula `sha256`; extrai metadados do arquivo; busca candidatos em providers; reconcilia e persiste.
- **Watcher**: monitora diretórios e dispara ingestão em background.
- **Identificação + scoring**: normaliza título/autores, valida ISBN, pontua candidatos e decide auto-aceitar vs. revisão.
- **Providers**: Open Library / Google Books / BookBrainz (e extensões futuras) com chamadas time-bounded.
- **Persistência + busca**: SQLite; indexação FTS5 para busca rápida.
- **Organizador**: gera manifesto (preview) com caminhos “canônicos”, aplica (move/rename) e permite rollback.
- **Review**: fila de revisão manual para casos não auto-aceitos.
- **API**: Axum expõe endpoints para catálogo, import, organização, revisão e OPDS.
- **Interface gráfica**: GTK4 (`mai-desktop`), no mesmo processo dos serviços, sem servidor HTTP.
- **OPDS (opcional)**: feed e download de arquivos para e-readers.

## Fluxo principal (end-to-end)

1. **Detecção**: `mai-import`/`/import/scan`/watcher detecta arquivos suportados.
2. **Fingerprint**: calcula `sha256` (dedup e rastreio).
3. **Extração**: lê metadados locais (EPUB/PDF/…).
4. **Normalização**: limpa/normaliza dados (título/autores/idioma/ISBN).
5. **Identificação**: consulta providers (por ISBN ou busca textual).
6. **Scoring**: ranqueia candidatos e decide auto-aceitar ou encaminhar para revisão.
7. **Persistência**: grava `work/edition/author/identifier/file/provider_hit/...`.
8. **Indexação**: atualiza FTS5 para busca (`search`).
9. **Organização**: (opcional) `preview/apply/rollback` para padronizar paths físicos.
10. **Revisão**: (opcional) resolve candidatos para completar metadados.

## Mapeamento do código (alto nível)

- `rust/crates/mai-core`: núcleo puro (domínio, ISBN, normalização, scoring).
- `rust/crates/mai-db`, `mai-extract`, `mai-providers`: SQLite/FTS5, extração de arquivos e provedores.
- `rust/crates/mai-runtime`: proteção do banco, fila de tarefas, watcher e organizador.
- `rust/crates/mai-api`: HTTP/WebSocket/OPDS (Axum).
- `rust/crates/mai-app`, `mai-desktop-core`, `mai-desktop`: serviços da interface, estado de tela e GTK4.
- `rust/crates/mai-cli`: binários `mai-api`, `mai-init-db`, `mai-import`, `mai-organize`, `mai-social`.

## Banco de dados e FTS5

- Schema: `db/schema.sql` (inclui tabela virtual `search` com FTS5 e triggers).
- Localização padrão: `var/data/mai.db` (configurável via `MAI_DB_PATH`).

## Configuração e runtime

- Config: variáveis `MAI_*` via `.env` (ver `.env.example`).
- Diretórios de runtime: `var/`, `tmp/`, `tmpdb/` (não commit).

