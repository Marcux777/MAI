# Repository Guidelines

MAI — gerenciador local-first de livros. O backend está migrando de Python para Rust
(`docs/specs/rust-backend-migration.md`, nível 2): o workspace `rust/` já tem os 7 crates das
fatias 1–3 e o backend Python segue no repositório, ainda coberto pelos testes.

## Contrato VSDD + Poteto
- **Perfil VSDD:** `software`; contrato `vsdd-project.yaml` (schema `vsdd-project/1`, projeto `mai`).
- **Verificação real:** `./scripts/verify-project` (`0` PASS, `1` FAIL, `3` BLOCKED). Exige
  `VSDD_MISSION_ID` e `VSDD_EVIDENCE_DIR=<repo>/.vsdd/evidence/<mission-id>`; grava o resultado por
  etapa em `$VSDD_EVIDENCE_DIR/stages/*.json`. Roda tudo offline: dependência fora do cache dá `3`,
  falha de teste dá `1`, nunca falso PASS.
- **Checagem arquitetural (Dune):** `./scripts/check-architecture` (regras D1–D5 no cabeçalho do script).
- **Calibração:** `.vsdd/calibration.yaml` (fixtures A/B/C, `verifier_paths`). Quem calibra é o
  Development Lead, no daemon. Mudar qualquer arquivo de `verifier_paths` exige recalibrar.
- **Pisos e exclusões:** `scripts/vsdd/verify-floors.json` (pisos por etapa e por crate) e
  `scripts/vsdd/test-exclusions.json` (todo teste excluído, ignorado ou em quarentena, com justificativa).
  Não pule teste em silêncio: declare-o lá.
- **Testes congelados** (verifier_paths): `tests/contract/**`, `tests/fixtures/**`,
  `rust/crates/*/tests/**`, `**/conftest.py`. Uma missão não edita esses testes para passar.
- **Contexto e estado:** `~/OpenBot/Shared/mai/CONTEXTO-INICIAL.md` e `STATE.md`.
- **Lições em estrutura:** `REVIEW.md`. `CLAUDE.md` é link para este arquivo.
- Não duplicar regras globais de `vsdd.md` aqui.

## Project Structure
- `rust/`: workspace Cargo (`rust/Cargo.toml`, `rust/Cargo.lock`), crates em `rust/crates/`:
  - `mai-core`: núcleo funcional puro (domínio, ISBN, normalização, scoring/reconcile, namer, Goodreads, traits de porta). Sem I/O.
  - `mai-db` (SQLite/FTS5), `mai-extract` (EPUB/PDF/MOBI), `mai-providers` (OpenLibrary, Google Books, BookBrainz): adaptadores de saída.
  - `mai-runtime` (fila de tarefas, watcher, organizador, contenção de caminhos), `mai-api` (Axum HTTP/WS/OPDS).
  - `mai-cli`: composition root; binários `mai-api`, `mai-init-db`, `mai-import`, `mai-organize`, `mai-social`.
  - Direção de dependências imposta por `scripts/check-architecture` (D2): adaptadores dependem de `mai-core`; ninguém depende de `mai-cli`.
- `src/mai/`: backend Python legado (FastAPI routes, ingestion pipeline, organizer, review, SQLite/SQLAlchemy layer).
- `src/mai_qt/`: Qt (PySide6) desktop UI. O backend `mai` nunca importa `mai_qt` nem PySide6 (D5).
- `db/schema.sql`: SQLite schema (includes FTS5 search tables; `search` usa `contentless_delete=1`).
- `scripts/`: helper scripts for local dev/demo data; `scripts/verify-project`, `scripts/check-architecture` e `scripts/vsdd/` são o verificador VSDD.
- `tests/`: pytest suite; `tests/contract/` testa os binários Rust de fora (precisam de `MAI_API_BIN`).
- `docs/specs/`: specs VSDD (migração Rust e modelos TLA+ em `docs/specs/tla`).
- `var/`, `tmp/`, `tmpdb/`, `beta_pack/` (gerado): local runtime artifacts (do not commit).

## Build, Test, and Development Commands
- Install Python (editable): `python -m venv .venv && source .venv/bin/activate && pip install -e ".[dev]"`
- Ambiente Python travado (o que o verificador usa): `uv sync --frozen --offline --no-install-project --extra dev --python 3.11` (lock: `uv.lock`).
- Rust: `cargo build --workspace --offline --locked --manifest-path rust/Cargo.toml`; testes: `cargo test --workspace --offline --locked --no-fail-fast --manifest-path rust/Cargo.toml`.
- Binário com failpoints (testes de crash): `cargo build -p mai-cli --features test-failpoints --manifest-path rust/Cargo.toml`.
- Initialize DB: `mai-init-db` (creates `var/data/mai.db` and applies `db/schema.sql`)
- Run API (dev): `mai-api` (configure with `MAI_API_HOST`, `MAI_API_PORT`; o binário Rust lê `MAI_*` em `mai-api/src/config.rs`)
- Ingest/import: `mai-import <path>` (scan files); `mai-import --watch <path>` (watchdog mode)
- Organizer: `mai-organize preview --root <dest>` → `mai-organize apply <manifest_id>`; rollback with `mai-organize rollback <manifest_id>`
- Run desktop app: `mai-qt`
- Tests: `pytest -q` (os de contrato precisam de `MAI_API_BIN=<target>/debug/mai-api` e, para crash, `MAI_API_FAILPOINTS_BIN`); verificação completa: `./scripts/verify-project`.

## Coding Style & Naming Conventions
- Python 3.11+; prefer type hints and `pathlib.Path`.
- Keep modules cohesive and follow existing layout (`mai.ingest.*`, `mai.organizer.*`, `mai.api.routes.*`).
- Use `snake_case` for functions/vars, `PascalCase` for classes, `UPPER_CASE` for constants.
- If available in your environment, use `ruff` for lint/format: `ruff check .` and `ruff format .` (optional: `mypy`).
- Rust: edition 2021, dependências pelo `[workspace.dependencies]`; `unsafe` só nos arquivos auditados de `mai-runtime` (D4).

## Performance-First Guidelines
- MAI is local-first: keep “hot paths” fast (SQLite/FTS queries, hashing, organizer ops).
- Avoid N+1 DB access; prefer `selectinload` and batched queries.
- Network/provider calls must be optional, time-bounded, and must not block UI threads.
- When changing search/ingest/organizer code, include a brief perf note in the PR (expected latency/throughput impact).

## Testing Guidelines
- Framework: `pytest` (+ `pytest-asyncio` where needed); Rust: `cargo test` (+ `proptest`, `wiremock`).
- Naming: `tests/test_*.py`; add/adjust tests with new behavior and bug fixes.
- Testes Qt rodam headless (`QT_QPA_PLATFORM=offscreen`); teste que não rode headless vai declarado em `scripts/vsdd/test-exclusions.json`.

## Commit & Pull Request Guidelines
- For new work, use **Conventional Commits**: `feat:`, `fix:`, `perf:`, `refactor:`, `test:`, `docs:`, `chore:` (example from history: “Harden repo hygiene”).
- PRs should include: summary, rationale, how to run (`pytest -q`, relevant CLI command), and any config/env changes.
- If UI changes are visible, add a screenshot/GIF; if behavior changes, link the related issue/task.
- Nenhum agente faz push, merge ou PR sem aprovação do usuário.
