# Repository Guidelines

MAI — gerenciador local-first de livros, escrito em Rust (workspace `rust/`). O Python (backend antigo, interface
Qt e testes) foi removido em 28/11/2026 a pedido do usuário; o último estado com ele é o commit `c8f7741`.
A interface gráfica é GTK4 (`mai-desktop`; SPEC-UI-1, etapa 1).

## Contrato VSDD + Poteto
- **Perfil VSDD:** `software`; contrato `vsdd-project.yaml` (schema `vsdd-project/1`, projeto `mai`).
- **Verificação real:** `./scripts/verify-project` (`0` PASS, `1` FAIL, `3` BLOCKED). Exige
  `VSDD_MISSION_ID` e `VSDD_EVIDENCE_DIR=<repo>/.vsdd/evidence/<mission-id>`; grava o resultado por
  etapa em `$VSDD_EVIDENCE_DIR/stages/*.json`. Roda tudo offline: dependência fora do cache dá `3`,
  falha de teste dá `1`, nunca falso PASS. Usa bash, `jq`, `cargo`, `pdftotext` (pacote `poppler-utils`, sem ele
  as etapas cargo dão `3`) e `gtk4-broadwayd` (teste de tela); os testes do sumarizador são
  `scripts/vsdd/verify-evidence-check.sh`.
- **Checagem arquitetural (Dune):** `./scripts/check-architecture` (regras D1–D5 no cabeçalho do script).
- **Calibração:** `.vsdd/calibration.yaml` (fixtures A/B/C, `verifier_paths`). Quem calibra é o
  Development Lead, no daemon. Mudar qualquer arquivo de `verifier_paths` exige recalibrar.
- **Pisos e exclusões:** `scripts/vsdd/verify-floors.json` (pisos por etapa e por crate) e
  `scripts/vsdd/test-exclusions.json` (todo teste excluído, ignorado ou em quarentena, com justificativa).
  Não pule teste em silêncio: declare-o lá.
- **Testes congelados** (verifier_paths): `tests/fixtures/**`, `rust/crates/*/tests/**`. Uma missão não edita
  esses testes para passar.
- **Contexto e estado:** `~/OpenBot/Shared/mai/CONTEXTO-INICIAL.md` e `STATE.md`.
- **Lições em estrutura:** `REVIEW.md`. `CLAUDE.md` é link para este arquivo.
- Não duplicar regras globais de `vsdd.md` aqui.

## Project Structure
- `rust/`: workspace Cargo (`rust/Cargo.toml`, `rust/Cargo.lock`), crates em `rust/crates/`:
  - `mai-core`: núcleo funcional puro (domínio, ISBN, normalização, scoring/reconcile, namer, Goodreads, traits de porta). Sem I/O.
  - `mai-db` (SQLite/FTS5), `mai-extract` (EPUB/PDF/MOBI), `mai-providers` (OpenLibrary, Google Books, BookBrainz): adaptadores de saída.
  - `mai-runtime` (fila de tarefas, watcher, organizador, contenção de caminhos), `mai-api` (Axum HTTP/WS/OPDS).
  - `mai-cli`: composition root; binários `mai-api`, `mai-init-db`, `mai-import`, `mai-organize`, `mai-social`.
  - `mai-app` (serviços da interface, sem HTTP nem GTK), `mai-desktop-core` (estado de tela, sem GTK nem banco),
    `mai-desktop` (GTK4). A interface não acessa o banco diretamente.
  - Direção de dependências imposta por `scripts/check-architecture` (D2): adaptadores dependem de `mai-core`; ninguém depende de `mai-cli`.
- `db/schema.sql`: SQLite schema (includes FTS5 search tables; `search` usa `contentless_delete=1`).
- `scripts/`: helper scripts for local dev/demo data; `scripts/verify-project`, `scripts/check-architecture` e `scripts/vsdd/` são o verificador VSDD.
- `tests/`: fixtures usadas pelos testes Rust e o mapa de equivalência (histórico).
- `docs/specs/`: specs VSDD (migração Rust e modelos TLA+ em `docs/specs/tla`).
- `var/`, `tmp/`: local runtime artifacts (do not commit). `docs/archive/`: documentos da era Python/Qt.

## Build, Test, and Development Commands
- Compilar: `cargo build --workspace --offline --locked --manifest-path rust/Cargo.toml`.
- Testar: `cargo test --workspace --offline --locked --no-fail-fast --manifest-path rust/Cargo.toml`.
- Testes com failpoints: `cargo test -p mai-runtime --features test-failpoints --offline --locked --manifest-path rust/Cargo.toml`.
- Banco: `MAI_DB_PATH=<caminho absoluto> mai-init-db --create` (`--check` inspeciona um banco existente).
- Interface: `cargo run --manifest-path rust/Cargo.toml -p mai-desktop --bin mai-desktop`. Capturas (acervo sintético):
  `scripts/vsdd/with-broadway.sh /tmp cargo run --manifest-path rust/Cargo.toml -p mai-desktop --features shots --bin mai-desktop-shots -- <pasta absoluta>`.
  Teste de widget: etapa `ui-smoke` do verify-project (precisa de `gtk4-broadwayd`).
- API: `mai-api` (configure com `MAI_*`, ver `rust/crates/mai-api/src/config.rs`).
- Importar: `mai-import <pasta>`; `mai-import --watch <pasta>`.
- Organizar: `mai-organize preview --root <destino>` → `mai-organize apply <id>`; desfazer com `mai-organize rollback <id>`.
- Verificação completa: `./scripts/check-architecture` e `./scripts/verify-project`.
- Docker Linux (Ubuntu 24.04, igual à CI): `scripts/docker-dev build`, `fetch`, `up`, `shell`, `verify`, `down`. Código só para leitura, sem rede fora do `fetch`; o contêiner recusa subir numa árvore com banco, `.env` ou chave (por isso não roda em `~/p/MAI`, que tem `var/data/mai.db`).

## Coding Style & Naming Conventions
- Rust: edition 2021, dependências pelo `[workspace.dependencies]`; `unsafe` só nos arquivos auditados (D4).
- Nenhum arquivo Python no repositório (D5).

## Performance-First Guidelines
- MAI is local-first: keep “hot paths” fast (SQLite/FTS queries, hashing, organizer ops).
- Avoid N+1 DB access; prefer `selectinload` and batched queries.
- Network/provider calls must be optional, time-bounded, and must not block UI threads.
- When changing search/ingest/organizer code, include a brief perf note in the PR (expected latency/throughput impact).

## Testing Guidelines
- `cargo test` (+ `proptest`, `wiremock`); acrescente ou ajuste testes com comportamento novo e correção de defeito.
- Teste ignorado ou filtrado vai declarado em `scripts/vsdd/test-exclusions.json`.

## Commit & Pull Request Guidelines
- For new work, use **Conventional Commits**: `feat:`, `fix:`, `perf:`, `refactor:`, `test:`, `docs:`, `chore:` (example from history: “Harden repo hygiene”).
- PRs should include: summary, rationale, how to run (`./scripts/verify-project`, relevant CLI command), and any config/env changes.
- If UI changes are visible, add a screenshot/GIF; if behavior changes, link the related issue/task.
- Nenhum agente faz push, merge ou PR sem aprovação do usuário.
