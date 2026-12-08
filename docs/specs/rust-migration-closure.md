# Matriz normativa de fechamento: migração do MAI para Rust

- **Revisão:** 4 (2026-11-26). **Estado:** `rascunho`, sem revisão independente. Nenhum critério está cumprido nesta revisão.
- **Contrato:** decisões do usuário, mensagem 1666 do canal MAI, texto integral em `~/OpenBot/Shared/specs/mai-rust-goal/DECISOES.md` (apagado em 2026-12-08). Elas prevalecem sobre esta matriz, sobre `META.md` e sobre as specs.
- **Regra única:** esta é a **única** lista de critérios de fechamento da migração e **se basta**: todo comando de verificação está aqui. R16.x, M1–M12, o §7 da spec de base e as tabelas de critérios anteriores são **registro** (`rust-backend-migration-history.md`). Se outro texto parecer criar, afrouxar ou contradizer um critério, vale esta matriz, e a contradição é tratada como achado.
- **Specs normativas:** `rust-backend-migration.md` rev. 18 (núcleo: REQ1–REQ15, REQ5 com o §A0, N16.x, §4.1–§4.2, §6) e `rust-desktop-ui.md` rev. 5 (interface). Esta matriz referencia os requisitos sem repeti-los.
- **Mudanças da rev. 4 (sobre a rev. 3, SHA-256 `58008db2…20e9d`):** correção conjunta da A0 (VSDD seq. 1741; Segurança seq. 1755): E0 com `$T` em disco não volátil e regra de diretório atual possível; pontos de injeção e testes de corrida que podem passar; testes de `-wal`, de diário pendente, de queda e de SQL externo; recusa de `tmpfs` testada por injeção; gravações automáticas na AC-1. Conflitos entre os revisores em `rust-desktop-ui.md` §10. Nada mais muda.
- **Mudanças da rev. 3 (sobre a rev. 2, SHA-256 `a8985725…80ad6`):** correção pontual da A0 e dos itens indicados (VSDD seq. 1720; Segurança seq. 1722): E0 com `CARGO_HOME` e `RUSTUP_HOME`; base do G12 = `Cargo.lock` do manifesto fix16; AC-1 restrita à proteção estrutural e nova AC-12 condicional à D15; AC-4 com modo exclusivo, conferência por `stat` e token com lista de mudanças e versão; AC-8 com prova de trava, NFS/SMB e `HAS_MOVED`; nova AC-13 (`--schema`); limite do diff de `tests/contract` (AC-14); ponto de injeção nos testes de corrida; NUC-2 na A0; DEP-2, PKG-2, PKG-3, PKG-5 e MP-4 ajustados. A tabela achado→correção está no §10 de `rust-desktop-ui.md`.
- **Mudanças da rev. 2 (sobre a rev. 1, SHA-256 `793aaf77…9beefa`):** nova fatia **A0** (proteção dos acervos nos cinco binários atuais), que vem antes de tudo; G0 (guarda dos bancos reais) e ambiente de teste E0; G12 aplicado quando o `Cargo.lock` muda; baseline reproduzível; comandos de R16.6 e R16.7 trazidos para cá; SEC-8 condicional a D3; MP-1 e MP-3 com evidência; 31 oráculos. A tabela achado→correção está no §10 de `rust-desktop-ui.md`.

## 1. Legenda

- **Tipo:** `O`, obrigatório; `C`, condicional (a condição vem entre colchetes; enquanto ela não for decidida, o item fica `INCOMPLETE` e trava a fatia indicada); `NA`, não aplicável, com o motivo.
- **Estado** segue o `vsdd.md`: `SATISFIED`, `VERIFIED_*` (com a classe), `FAILED`, `INCOMPLETE` e `NOT_APPLICABLE`. Nesta revisão, todos os `O` e `C` estão `INCOMPLETE`.
- **Evidência:** comando executado sobre candidato congelado (`sha256sum -c` antes e depois), com log `tmp/rust-migration/<fatia>-*.log` contendo `RESULT … exit=`; ou parecer registrado (número da mensagem). Evidência anterior só vale se o escopo e as dependências não mudaram.
- **Offline:** depois do provisionamento (DEP-2), todo comando roda com `--offline --locked` e sem rede.
- **E0, ambiente de teste:** antes do `env -i`, guardar `CH="${CARGO_HOME:-$HOME/.cargo}"` e `RH="${RUSTUP_HOME:-$HOME/.rustup}"`; então todo teste (G3, G4, G6, G8 e EQ-1) roda sob `env -i PATH="$PATH" LANG=C.UTF-8 HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_DATA_HOME="$T/data" XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" TMPDIR="$T/tmp" CARGO_HOME="$CH" RUSTUP_HOME="$RH"` (sem os dois últimos, o rustup não acha o toolchain; VSDD seq. 1720, B2; Segurança seq. 1722, item 4), com `$T` criado em disco local não volátil (`T=$(mktemp -d /var/tmp/mai-e0.XXXXXX)`) e nenhuma variável `MAI_*` além das que o próprio teste define. Em G6 e EQ-1, o diretório atual fica dentro de `$T`. Em G3, G4 e G8, o diretório atual de cada teste é o do crate, fixado pelo `cargo`. Todo arquivo que o teste cria ou grava fica dentro de `$T`, por caminho absoluto; fora de `$T`, o teste só lê arquivos versionados do repositório, binários compilados e o toolchain. Os bancos reais são conferidos por G0. Nesses três gates, o `cargo` roda com `--manifest-path` (VSDD seq. 1741, V2).
- Nas tabelas, `\|` é só o escape de `|` do Markdown; no shell, use `|`.

## 2. Gates base (lista única)

Rodam em toda fatia, nesta ordem, na raiz de `rust/` salvo indicação. Substituem R16.10 e os gates `fix11` a `fix16`.

| ID | Tipo | Comando | Esperado |
| --- | --- | --- | --- |
| G0 | O | Na raiz: `scripts/guard-real-dbs.sh before` antes de G1 e `scripts/guard-real-dbs.sh after` depois do último gate. O script (criado na A0) grava `stat -c '%d %i %s %Y %y'` de `~/.mai/data/mai.db` e `<repo>/var/data/mai.db` e dos seus `-wal`, `-shm` e `-journal` (ausência também é registrada) e compara | `after` igual a `before`; senão `FAILED` e a fatia não fecha |
| G1 | O | `cargo build --offline --locked --workspace --bins` | `exit=0` |
| G2 | O | `cargo build --offline --locked -p mai-cli --features mai-api/test-failpoints --target-dir target/failpoints` | `exit=0` |
| G3 | O | Sob E0: `cargo test --offline --locked --workspace` | `exit=0`; cada `ignored` listado em NR-1 |
| G4 | O | Sob E0: `cargo test --offline --locked -p mai-runtime --features test-failpoints` | `exit=0`; ignorados em NR-1 |
| G5 | O | `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` e o mesmo com `--features mai-runtime/test-failpoints,mai-api/test-failpoints` em `-p mai-runtime -p mai-api` | `exit=0` nos dois |
| G6 | O até PY-3; depois NA (o Python não existe mais) | Sob E0, com o diretório atual em `$T` e `R` igual à raiz do repositório: `PYTHONDONTWRITEBYTECODE=1 "$R/.venv/bin/python" -m pytest -q -rs -p no:cacheprovider --rootdir="$R" "$R/tests/contract"` | `exit=0`, nenhuma linha `SKIPPED`. `tests/qt/` (rascunho cancelado) e `tmp/rust-migration/snapshot-c7` **não** fazem parte de gate algum |
| G7 | C [a partir da U9] | Sob E0: `cargo test --offline --locked -p mai-contract` | `exit=0`; contagem ≥ G6 |
| G8 | C [a partir da U1] | Sob E0: `cargo test --offline --locked -p mai-app -p mai-desktop-core` e o teste de widget de `rust-desktop-ui.md` §8 | `exit=0` |
| G9 | O | Na raiz: `git diff --check` e, para arquivo novo não rastreado, `git diff --no-index --check /dev/null <arquivo>` | sem saída |
| G10 | O | `sha256sum -c <fatia>-freeze.sha256` antes e depois dos gates | `OK` em todos |
| G11 | O | Repetição: G3 e G4 com `for i in $(seq 20); do …; done` | 20 de 20 `exit=0` |
| G12 | O quando o lock muda; NA registrado quando não muda | Na raiz: `grep '  rust/Cargo.lock$' <manifesto base> \| sha256sum -c --status -`. A base é o manifesto do último candidato aprovado que contém o lock; na época, `~/OpenBot/Shared/specs/mai-rust-goal/fix16/fix16-freeze.sha256` (apagado em 2026-12-08; SHA-256 do lock `1647816b…02b06`, igual ao atual; o lock já difere do HEAD em 9 linhas, por isso o HEAD não serve de base; Segurança seq. 1722, item 5). Se mudou: DEP-4 inteiro. Se não mudou: o log grava `RESULT G12 not-applicable lock-unchanged sha256=<sha do Cargo.lock>`; nunca pula em silêncio | Lock mudou: DEP-4 `exit=0` (ou a alternativa de DEP-4 aceita pelo usuário). Fatia que muda o lock sem uma das duas fica `INCOMPLETE` |

Os pytest da raiz (`tests/test_*.py`) não são gate do Rust: eles servem ao baseline (EQ-1).

## 3. Matriz

### 3.0 Núcleo (antigos M2, M8, M10, M11 e M12)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| NUC-1 | O | Rastreabilidade de REQ1–REQ15: candidato, comando e parecer na coluna de evidência do §3.3 da spec de base, com um teste por subitem de REQ9, REQ10, REQ11 e REQ15 | Tabela preenchida e conferida pela VSDD | F4 |
| NUC-2 | O | `model_code_correspondence` de `Organizer.tla` e `TaskQueue.tla` registrada (§6 da spec de base), inclusive a troca do objeto da trava de instância na A0; o modelo continua `VERIFIED_MODEL_BOUNDED`, só o modelo | Registro com o harness `test-failpoints` e as falhas injetadas | A0 (trava), F4 |
| NUC-3 | O | Cada decisão do usuário registrada com a mensagem de origem: C1 P1–P8 (§4.2), lacunas (c11)–(c13), L19, L20, L24, L25, D3, D4, D7, D8, D10–D15 | Lista com o número de cada mensagem; sem mensagem, o item não conta | todas |
| NUC-4 | O | Esquema com dono único em Rust (`db/schema.sql` embutido, `open_and_init`); nenhum código fora de `mai-db` cria ou altera tabelas | `grep -rnE 'CREATE (TABLE\|VIRTUAL TABLE\|TRIGGER)' rust/crates --include=*.rs` só em `mai-db` e em testes | A0, U10 |
| NUC-5 | O | Higiene: `.gitignore` com `rust/target/`; nenhum artefato (`rust/target`, `dist/`, `build/`, `var/`, `tmp/`, bancos) em commit; commits em Conventional Commits, só com autorização do usuário | `git status --porcelain` e `git diff --cached --name-only` conferidos antes de cada commit autorizado | todas |

### 3.1 A0: proteção dos acervos (primeira fatia)

Requisitos em `rust-backend-migration.md` §A0 (REQ5). Vale para os cinco binários atuais (`mai-api`, `mai-import`, `mai-init-db`, `mai-organize`, `mai-social`) e, depois, para o desktop pelo mesmo módulo. A parte estrutural não depende de GTK4 nem de D3–D14, e não muda o `Cargo.lock` (G12 fica NA registrado contra a base fix16). O **fechamento** da A0 depende da D15 (AC-12). Até a A0 fechar, nenhum binário Rust roda contra banco real.

Testes de corrida (AC-3, AC-4, AC-9): cada um usa um ponto de injeção da feature de teste (`catalog_before_exclusive`, `catalog_after_copy`, `catalog_between_backup_and_recheck`) em que outro processo age; se tentar gravar com travas POSIX depois de tomado o modo exclusivo, tem de ser recusado; e confere que o ponto foi alcançado; sem isso o teste não conta (VSDD seq. 1720, N-3).

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| AC-1 | O | **Proteção estrutural:** nenhuma entrada muda a estrutura do banco existente (esquema, colunas, `journal_mode`, índice de busca, atualização futura do esquema, SQL externo), nem o mescla, sobrescreve ou apaga, sem autorização específica e cópia verificada. **Gravações de uso normal** (importar, editar, excluir pelo catálogo, organizar, revisar, importação social) **gravam sem autorização** enquanto D15 estiver pendente, e as gravações automáticas do item 11 (§A0, item 11; Segurança seq. 1722, item 3, e seq. 1755, item 7) | Os testes `a0_<binário>_*` abaixo, um conjunto por binário, cada um com mutação | A0 |
| AC-7 | O | Sem caminho implícito: `MAI_DB_PATH` ausente ⇒ `exit=2` e evento `db_path_required`; relativo ⇒ `db_path_not_absolute`; banco ausente fora de `mai-init-db --create` ⇒ `db_not_found`. Nada é criado (nem pasta, banco, `-wal`, trava ou backup) | `a0_<bin>_no_db_path`, `a0_<bin>_relative_db_path`, `a0_<bin>_absent_db_never_created`: listagem recursiva e `stat` do TempDir iguais antes e depois | A0 |
| AC-8 | O | Trava antes de qualquer abertura, num ponto único (`mai_runtime::catalog`; antigo F4-8), sobre o arquivo do banco: resolução por componente sem seguir link, `nlink == 1`, sistema de arquivos local (NFS e SMB recusados), `flock(LOCK_EX\|LOCK_NB)` no próprio arquivo; depois que o SQLite abre, `SQLITE_FCNTL_HAS_MOVED = 0` e `dev`/`ino` do caminho iguais aos do descritor travado, antes de qualquer escrita; `DbPool::open` e `open_and_init` só aceitam a prova de trava (`LockedCatalog`) | `a0_<bin>_lock_held_refuses_before_any_file`; `a0_<bin>_symlink_path_refused`; `a0_<bin>_hardlink_refused`; `a0_network_fs_refused` (por `fstatfs` simulado na feature de teste); `a0_identity_swap_after_open_refused`; mutação que tira cada checagem. `grep -rnE 'DbPool::open\|Connection::open\|open_and_init' rust/crates --include=*.rs` só em `mai_runtime::catalog`, em `mai-db` e em testes (VSDD N6, N-5; Segurança seq. 1722, itens 6 e 7) | A0 |
| AC-9 | O | Nenhum código abre e fecha o arquivo do banco, ou seus `-wal`/`-journal`, enquanto houver conexão SQLite aberta nele no mesmo processo (fechar outro descritor solta as travas POSIX do SQLite); o descritor da trava fica aberto até depois de fechar todas as conexões | `a0_lock_fd_outlives_connections` com escritor concorrente; mutação que fecha a trava antes | A0 |
| AC-3 | O | Inspeção somente leitura por cópia (Segurança 1696, item 3): recusa com `-journal` pendente (não vazio, salvo quando os primeiros 28 bytes são todos zero; `rust-backend-migration.md` §A0, item 5); identidade e SHA-256 de banco, `-wal` e `-journal` antes e depois (mudou ⇒ descarta); nunca no processo que tem aquele banco aberto; cópia aberta sem confiar no esquema | `a0_inspect_rollback_mode_with_active_writer`, `a0_inspect_wal_mode_with_active_writer_and_wal_reset`, `a0_inspect_refuses_hot_journal`, `a0_inspect_zeroed_journal_header_not_pending` (VSDD seq. 1741, V4), `a0_inspect_refuses_db_open_in_process`, `a0_inspect_untrusted_schema`; em todos, os arquivos originais com SHA-256 e `stat` iguais e nenhum arquivo novo ao lado; mutação em cada regra | A0 (biblioteca e `mai-init-db --check`); U1 (tela) |
| AC-4 | O | Mudança estrutural só com `MAI_AUTHORIZE_DB_UPGRADE` igual ao token (versão alvo do esquema, hash da lista `needs` e identidade medida antes de o SQLite abrir; §A0, item 4) e `MAI_BACKUP_DIR` absoluto, fora da pasta do banco e não volátil; `PRAGMA locking_mode = EXCLUSIVE` e `BEGIN EXCLUSIVE` desde antes da cópia até o fim da migração; cópia verificada (backup online da mesma conexão, `O_EXCL`, `0600`, nome único, `fsync`, `integrity_check = ok`); conferência depois da cópia **só por `fstat`/`stat` e `data_version`, sem abrir nem ler os arquivos do banco**; `needs` calculado migrando a cópia, e abertura sem `needs` sem DDL (Segurança seq. 1722, itens 1 e 3; VSDD seq. 1720, B1) | `a0_<bin>_upgrade_without_authorization_refused`, `a0_<bin>_upgrade_wrong_identity_refused`, `a0_token_for_other_schema_version_or_needs_refused`, `a0_<bin>_upgrade_with_authorization_backs_up_then_migrates`, `a0_exclusive_lock_blocks_posix_writer_until_migration_ends` (rollback e WAL), `a0_wal_other_reader_or_parked_connection_is_db_busy`, `a0_rollback_active_reader_is_db_busy`, `a0_rollback_parked_connection_cannot_read_or_write_until_end`, `a0_backup_dir_same_as_db_dir_or_tmpfs_refused`, `a0_backup_never_overwrites_or_deletes_existing`, `a0_posix_writer_refused_between_backup_and_migration`, `a0_file_touched_between_backup_and_recheck_aborts` (o teste muda o `mtime` do banco por `utimensat`, sem abrir o arquivo), `a0_wal_append_between_token_and_exclusive_aborts` (ponto `catalog_before_exclusive`; VSDD seq. 1741, V1), `a0_rollback_write_between_token_and_exclusive_aborts`, `a0_open_without_needs_runs_no_ddl` (sem `schema.sql`, colunas aditivas nem `journal_mode`; V3), `a0_crash_before_first_write_same_token_new_backup`, `a0_crash_hot_journal_refused_and_backup_copy_opens`, `a0_crash_after_wal_switch_needs_new_check`; a recusa de `tmpfs` é testada com `fstatfs` injetado pela feature de teste; mutações: sem modo exclusivo, conferência que reabre o arquivo para calcular hash, token sem a lista `needs` | A0 |
| AC-5 | O | Criar só por `mai-init-db --create` num caminho que não existe; configuração ilegível é erro; banco e pasta externos conferidos (dono, tipo, link, escrita por outros) | `a0_init_create_refuses_existing`, `a0_external_dir_group_writable_refused`; no desktop, a tabela de casos de UI-C3 (U1) e a troca de banco (U7) | A0, U1, U7 |
| AC-6 | O | Desenvolvimento e verificação só com bancos sintéticos ou cópias isoladas | G0 em toda fatia; E0 em todo teste; `grep -rnE 'var/data/mai\.db\|\.mai/data' rust/crates --include=*.rs` só no módulo de candidatos de `mai-desktop-core` (UI-C3) e nunca em teste (vale depois que a A0 tirar o padrão de `mai-api/src/config.rs:107`) | A0 em diante |
| AC-10 | O | Divergências intencionais da A0 registradas no mapa de equivalência, com o efeito para o usuário (`rust-backend-migration.md` §A0, "Efeito para o usuário", itens a–l), incluindo, enquanto D15 estiver pendente, que as gravações de uso normal ocorrem sem autorização, e que com o `mai-api` ativo até comandos só de leitura são recusados (VSDD N-4) | Linhas `DIVERGÊNCIA` em `tests/equivalence/MAPA.md` | A0 |
| AC-12 | C [D15] | D15 = (a): gravações de uso normal sem autorização; verificação: os testes de AC-1 mostram que só mudança estrutural, SQL externo, mesclar, sobrescrever ou apagar pedem autorização, e um teste por binário mostra que o uso normal grava. D15 = (b): além disso, cada processo da CLI e da API recusa a primeira gravação sem `MAI_AUTHORIZE_DB_WRITE` igual à identidade (`db_write_requires_authorization`, leitura continua) e o desktop pede confirmação por sessão; verificação: `a0_<bin>_write_without_session_authorization_refused` e `a0_<bin>_write_with_session_authorization_ok`, com mutação | Conforme a opção decidida | Fechamento da A0 |
| AC-13 | O | `mai-init-db --schema` (Segurança seq. 1722, item 2): sem autorização só no arquivo recém-criado por `--create` no mesmo processo; em banco existente, `needs` inclui `sql_externo:<SHA-256 do SQL>`, o token inclui esse hash e a execução segue AC-4 | `a0_init_db_schema_on_new_db_ok`, `a0_init_db_schema_on_existing_requires_token_bound_to_sql_sha`, `a0_init_db_schema_changed_file_needs_new_token`, `a0_init_db_schema_escape_statements_refused` (banco novo e existente), `a0_init_db_schema_not_run_during_check`, com mutação | A0 |
| AC-14 | O | O diff de `tests/contract` na A0 só muda a criação do banco (por `mai-init-db --create`) e, onde houver mudança estrutural, a autorização; nenhuma asserção removida ou afrouxada (VSDD seq. 1720, N-2) | `git diff -U0 -- tests/contract \| grep -cE '^-[^-].*assert'` dá `0`; diff revisto pela VSDD | A0 |

### 3.2 Fatia 4, lado Rust (spec de base, REQ16)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| F4-1 | O | N16.1, N16.2, N16.4 e N16.5 como na rev. 16 | G0–G12 sobre o candidato; deltas `fix14` e `fix16` com parecer (VSDD 1660 APPROVE, Segurança 1672 APROVADO para o fix16) | F4 |
| F4-2 | O | Ajustes do fix16: kernel ≥ 5.11 registrado (VSDD A1); dependência do O2 documentada (VSDD A2); asserção `not any('segredo' in n …)` (VSDD A3; Segurança A5); linhas > 100 colunas em `ingest.rs` (VSDD A4); `stdin` nulo testado com pipe (Segurança A1); descritor extra no fd 3 (Segurança A2); `close_range` negado automatizado (Segurança A3) | Teste ou diff de cada item; mutação para A1–A3 da Segurança | F4 |
| F4-3 | O | Temporários por instância (L21; Segurança 1672, item 7) | `rust-desktop-ui.md` UI-S3; teste com SIGKILL durante OCR e duas instâncias | F4 |
| F4-4 | O | Árvore de processos do auxiliar (L22) | Teste com auxiliar falso que cria neto: tudo encerrado até o limite + 1 s | F4 |
| F4-5 | C [D7 mantém `--listen-fd`] | Recusar `SO_REUSEPORT`; mutante do listener sem CLOEXEC derrubado (Segurança A4) | Teste de contrato e mutação | F4 |
| F4-6 | C [D7 retira `--listen-fd`] | Retirada sem perda: os testes de C3/C4 passam de `spawn_on_fd` para `--port` sem perder asserções (VSDD B5), inclusive o do `.env`; proteção, `close_range` e PDEATHSIG do auxiliar ficam. O teste `protect_pdeathsig` do `mai-api` sai junto com `MAI_MANAGED_PARENT_PID`; a propriedade que sobra ("nenhum auxiliar sobrevive ao `mai-api`") fica no teste do PDEATHSIG do auxiliar, com `SIGKILL` do `mai-api`, que tem de existir e passar antes da retirada (Segurança 1696, item 9) | Diff de asserções; as mutações do fix14 e do fix16 refeitas e derrubadas | F4 |
| F4-7 | O | R16.13: OCR real com a proteção ligada, no Docker | `docker build --target rust-test .` com `exit=0` | F4 ou U8 |

A antiga F4-8 (trava) agora é AC-8, na A0.

### 3.3 Acervos no desktop

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| AC-2 | O | Seleção explícita, sem escolha automática por tamanho ou data; origem, caminho, tamanho e data; aviso com mais de um candidato (UI-C3) | Testes de `mai-desktop-core` com 0, 1 e 2 candidatos sintéticos; falha se algum vier pré-selecionado | U1 |
| AC-11 | O | O desktop usa o mesmo `mai_runtime::catalog` (via `mai-app`) para trava, inspeção, cópia e autorização; a autorização da tela pede o fechamento do app antigo, que ignora a trava | Teste de widget: sem marcar "fechei o app antigo", o botão de usar fica desabilitado; `cargo tree -p mai-desktop -i mai-runtime` mostra o caminho por `mai-app` | U1 |

### 3.4 Arquitetura (decisão 2 do usuário)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| AR-1 | O | GTK4 no próprio processo, sem servidor HTTP obrigatório | `cargo tree --offline -p mai-desktop -i axum` vazio; teste: com o desktop aberto, listando e editando, nenhum descritor do processo é socket em escuta (cada socket de `/proc/self/fd` com `SO_ACCEPTCONN = 0`) | U1 |
| AR-2 | O | Desktop, CLI e API usam os mesmos serviços e contratos (`mai-app`) | `cargo tree -p mai-api -i mai-app` e `-p mai-cli -i mai-app` não vazios; `grep -rn 'mai_db::' rust/crates/mai-api/src/routes` vazio (VSDD N7); `tests/contract` sem alteração durante a extração, salvo o ajuste registrado da A0 (criar o banco por `mai-init-db --create`), e verde (G6) | U1–U5 |
| AR-3 | O | A interface não acessa SQLite nem tem regra de negócio | `cargo tree -p mai-desktop -p mai-desktop-core -e normal -i rusqlite` vazio; `grep -rnE 'mai_db\|mai_core::matching\|mai_core::namer' rust/crates/mai-desktop*` vazio | U1 |
| AR-4 | O | API mantida e opcional | G6/G7 verdes; o desktop roda sem o binário `mai-api` presente (teste) | todas |
| AR-5 | O | Sem regressão visual nem funcional na direção editorial | VIS-1 e EQ-5 | U1–U7 |

### 3.5 Equivalência funcional (decisão 3 do usuário)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| EQ-1 | O | Baseline reproduzível do Python, que não importa o `src/` vivo (VSDD B-1) | Procedimento de `rust-desktop-ui.md` §7.1: cópia congelada conferida (`SHA256SUMS` com SHA-256 `4ff709cc…37b6`) e extraída em `$T`; cópia do `.venv` sem o `.pth` editável; `PYTHONPATH=$T/base/src` na frente; prova de origem (`import mai, mai_qt` imprime caminhos dentro de `$T/base/src`); `QT_QPA_PLATFORM=offscreen`; E0; rede cortada por `unshare --user --map-root-user --net` (só loopback); provedores pelo dublê local; G0. Registro: `python -VV`, `pip freeze --all` (e o SHA-256 dessa saída), comando, saída integral, contagem de passados, falhos, ignorados e não coletados. Falha no baseline é registrada, não corrigida | U0 |
| EQ-2 | O | Mapa de funcionalidades, contratos e regressões | `tests/equivalence/MAPA.md`, uma linha por função: persistência, ingestão (arquivo, pasta, watcher, upload, OCR), busca (FTS, filtros, sintaxe inválida), deduplicação (SHA, ISBN), metadados e provedores, revisão, organização, rollback, exclusão (catálogo e disco), coleções, edição em lote, estatísticas, leitores (EPUB e PDF) e preview, capas, configurações, tarefas, OPDS, social (`src/mai/social`, `mai-social`, `POST /social/goodreads/import`), CLIs. Cada linha liga o oráculo Python, o teste Rust e a verificação pela interface; linha sem os três é `INCOMPLETE`. Divergência só como `DIVERGÊNCIA` com origem (§4.2 da spec de base, AC-10 ou decisão do usuário) | U0, atualizado em cada fatia |
| EQ-3 | O | Demonstração diferencial: o mesmo corpus sintético processado pelo Python do baseline (nas condições de EQ-1) e pelo Rust produz o mesmo catálogo normalizado, as mesmas buscas de um conjunto fixo, a mesma fila de revisão, os mesmos manifestos do organizador e as mesmas estatísticas. Provedores respondem pelo mesmo dublê local com respostas gravadas (`tests/equivalence/providers/`), nos dois lados | Comando versionado em `tests/equivalence/` que imprime `DIFF 0` ou as diferenças | U1–U5 |
| EQ-4 | O | Testes unitários, de integração e de contrato para cada linha de EQ-2 | G3, G4, G6/G7 e G8, com o nome de cada teste no mapa | todas |
| EQ-5 | O | Verificação pela interface real: os fluxos de `rust-desktop-ui.md` §5.1 no binário GTK4 (Broadway, automático, pela árvore de acessibilidade) e uma sessão manual do usuário no Wayland com roteiro escrito | Log do teste automático; roteiro com o resultado de cada passo, confirmado pelo usuário | U1–U7, U10 |
| EQ-6 | O | Os **31** testes-oráculo da interface (`rust-desktop-ui.md` §8) com contraparte Rust de mesmo nome (VSDD N5) | `cargo test … -- --list` contém cada nome | U1–U7 |
| EQ-7 | O | Empacotamento, CI, scripts e dependências operacionais equivalentes | PKG-1 a PKG-4 | U8 |
| VIS-1 | O | Direção editorial preservada: tokens de cor, espaço, raio e tipografia de `theme.py`; ícones; estados vazio, erro e carregando; inspetor; barra lateral responsiva; leitor de EPUB | Capturas lado a lado (baseline Qt × GTK4), com dados sintéticos, revisadas pelo usuário; teste que confere os tokens no CSS gerado | U1, U6, U7 |

### 3.6 Segurança e privacidade

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| SEC-1 | O | Segredos e ambiente: `MAI_GOOGLE_BOOKS_KEY` retirada do ambiente no início; o desktop ignora `MAI_*_BASE_URL`, `MAI_PROVIDER_TIMEOUT`, `MAI_TASK_MAX_ATTEMPTS`, `MAI_PDF_*`, `MAI_DISABLE_WATCHER`, `DISABLE_WATCHER` e `MAI_EBOOK_CHARS_PER_PAGE` (Segurança 1696, item 9); campo da chave mascarado | Teste com sentinela por variável; mutação | U1, U7 |
| SEC-2 | O | Importar e excluir: limites, extensão e saneamento de nome em `mai-app`; soltar só arquivo local regular, sem link, com os limites de D14; exclusão nunca fora das raízes | Testes em `mai-app` e no desktop; mutação | U3, U4 |
| SEC-3 | O | Abrir, preview e leitores: abrir sem seguir link e dentro das raízes, ou com confirmação; preview pelo descritor fixado com limites e cancelamento; EPUB pelo subconjunto saneado de UI-F8 (sem scripts nem recursos remotos), com limite de descompressão | Testes de UI-S2, UI-S8 e `epub_reader_*` com mutação | U6 |
| SEC-4 | O | Temporários: pasta privada por instância com trava; limpeza só das pastas cuja trava esteja livre | F4-3 | F4, U6 |
| SEC-5 | O | Capas: JPEG ou PNG conferidos pela assinatura, limite de pixels, conexão no IP validado; envio e uso de proxy conforme D11 | Testes do download com mutação | U6 |
| SEC-6 | O | Proteção e testes: log sanitizado, ganchos de teste só por feature e `RLIMIT_CORE = 0` desde a U1; release sem `test-hooks` **e** sem `test-failpoints` (Segurança 1696, item 7); testes de widget sob E0 com D-Bus privado; Broadway só com dados sintéticos; U0 testa a acessibilidade também com `PR_SET_DUMPABLE=0` | `cargo tree --offline --locked -e features -p mai-cli -p mai-desktop \| grep -cE 'test-failpoints\|test-hooks'` dá `0`; sonda de PKG-2(e) contra o binário de release do desktop e do `mai-api` | U0, U1, U8 |
| SEC-7 | O | C7, C9, C10, C11 (→ AC), C12 (→ PKG-2, PKG-5), C13 e C14 conforme o mapa de `rust-desktop-ui.md` §6 | Testes nomeados por condição | conforme o mapa |
| SEC-8 | C [D3] | D3 = remover: C1, C2 (desktop), C6, C8 e BC ficam `NA` (sem token, socket nem HTTP no desktop; AR-1). D3 = manter: o modo remoto segue `rust-desktop-ui.md` §5.4 (normativo), com teste por item (VSDD N1; Segurança 1696, item 7) | Conforme a decisão | U4–U6 |

### 3.7 Dependências (decisão 4 do usuário)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| DEP-1 | O | Cada crate nova justificada (uso, por que não há alternativa no workspace), com licença, `build.rs` e proc-macros | `rust/DEPENDENCIAS.md` revisado pela Segurança | U0 |
| DEP-2 | O | Provisionamento em etapas (Segurança 1696, item 6): (1) declarar as crates no `Cargo.toml` e atualizar só o `Cargo.lock` com `cargo update --workspace`, sem compilar (`cargo update -p <crate nova>` falha para crate ainda ausente do lock; Segurança seq. 1722, item 8); o diff do lock só pode **acrescentar** pacotes: nenhuma linha `version =` de pacote existente muda; (2) a Segurança revê o diff do lock; (3) `cargo fetch --locked`, que baixa sem rodar `build.rs`; (4) a Segurança revê `build.rs` e proc-macros das crates novas nos fontes baixados; (5) só então o primeiro build, offline. O `gtk4-devel` é instalado pelo usuário (`sudo dnf install gtk4-devel`) | Log de cada etapa; nenhum `cargo build` antes do parecer da etapa 4 | U0 |
| DEP-3 | O | Versões fixadas e origem única: `Cargo.lock` versionado; `--locked` em todo gate; crates novas com `=x.y.z`; todo `source` do lock é crates.io | `grep -E '^source = ' rust/Cargo.lock \| grep -vc 'registry+https://github.com/rust-lang/crates.io-index'` dá `0` | U0 |
| DEP-4 | C [D12] | D12 = autorizar: `cargo-deny` com versão fixada no pedido de autorização (`cargo install --locked cargo-deny --version =<x.y.z>`, sem privilégio) e base RustSec baixada no provisionamento; depois `cargo deny check --disable-fetch` offline, com a idade da base registrada. D12 = recusar: revisão manual da Segurança sobre o diff do lock, `cargo tree -e normal,build` e licenças de `cargo metadata`, **sem** checagem de vulnerabilidades conhecidas; esse risco residual vira L26 e só vale com aceite do usuário | `exit=0` ou parecer + aceite registrado | Toda fatia que muda o lock (G12) |
| DEP-5 | NA | Outras instalações privilegiadas | Fora da autorização do usuário | — |

### 3.8 Multiplataforma (decisão 2 do usuário)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| MP-1 | O | Todo uso exclusivo do Linux fica em módulo `#[cfg(target_os = "linux")]`; fora do Linux, o crate inerentemente Linux (`mai-runtime::fs_anchored`, `protection`, `catalog`, `mai-extract::ocr`) falha na compilação com `compile_error!` e os demais usam porta que devolve `Unsupported`, nunca um caminho mais fraco em silêncio. Lista: `openat2`, `renameat2`, `/proc/self/fd`, `prctl`, `close_range` (kernel ≥ 5.11), `flock`, `O_NOFOLLOW` por componente, `pre_exec`, Poppler/OCR externos, XDG, portais, Broadway, imagem Docker | `grep -rnE 'openat2\|renameat2\|prctl\|close_range\|flock\|pre_exec\|/proc/self\|O_NOFOLLOW\|XDG_' rust/crates --include=*.rs`: cada ocorrência dentro de módulo com `cfg(target_os = "linux")` (lista revisada pela VSDD) | A0, U1–U8 |
| MP-2 | O | Build e testes no Linux | G1–G12 | todas |
| MP-3 | NA | Build e suporte em macOS ou Windows | Fora desta migração. Evidência da possibilidade: MP-1 e MP-4 | — |
| MP-4 | C [alvo instalado] | `cargo check --offline --locked --target x86_64-pc-windows-gnu -p mai-core` sem erro. `mai-app` fica fora: ele depende de `mai-runtime`, que é Linux por desenho (MP-1, `compile_error!`), e por isso nunca compilaria em outro sistema (VSDD seq. 1720, N-1) | Hoje só `x86_64-unknown-linux-gnu` está instalado (`rustup target list --installed`), e instalar outro exige rede e autorização: fica em NR-1 (VSDD N3) | U1 |

### 3.9 Empacotamento, CI e scripts

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| PKG-1 | O | Desktop em release com `.desktop` e ícone; `mai-desktop --self-check` (sob E0; abre um banco sintético, lista, fecha, imprime `self-check ok`) | `cargo build --release --offline --locked -p mai-desktop`; o comando com `exit=0` | U8 |
| PKG-2 | O | Imagem do `mai-api` só com o backend Rust de produção (antigo R16.6; VSDD N8) | (a) `grep -nE 'test-failpoints\|--features' Dockerfile; echo "exit=$?"` ⇒ `exit=1`; (b) `cd rust && cargo tree --offline --locked -p mai-cli -e features \| grep -c test-failpoints` ⇒ `0`; (c) `docker build --target runtime -t mai:a .` ⇒ `exit 0`; (d) `docker run --rm --entrypoint sh mai:a -c 'b=$(command -v mai-api); head -c4 "$b" \| od -An -c; command -v pdftotext tesseract; id -u; command -v python3 python \|\| echo sem-python'` ⇒ `177   E   L   F`, dois caminhos, UID `≠ 0`, `sem-python`; (e) sonda: `docker run --rm -e MAI_TEST_FAILPOINT=staging_lock_open -e MAI_TEST_FAILPOINT_ACTION=exit -e MAI_DB_PATH=/tmp/p/mai.db -e MAI_UPLOAD_DIR=/tmp/p/up --entrypoint sh mai:a -c 'mkdir -p -m 0700 /tmp/p/up && mai-init-db --create >/dev/null 2>&1; timeout 5 mai-api --host 127.0.0.1 --port 0 2>/tmp/e; echo "exit=$?"; grep -c api_listening /tmp/e'` ⇒ `exit=124` e `1` (gancho inerte); controle no host com `rust/target/failpoints/debug/mai-api` e banco sintético sob E0 ⇒ `exit=86` e `0`. O estágio Rust usa exatamente `cargo build --release --locked -p mai-cli`; o healthcheck não usa Python | U8 |
| PKG-3 | C [D4] | Compose seguro (antigo R16.7). D4 = só a API: sem serviço `qt`. D4 = manter: serviço `qt` com o desktop Rust e os mesmos critérios | (a) `grep -nE ':-mai\}\|MAI_BIND\|/:/host\|\$\{HOME\}' docker-compose.yml; echo "exit=$?"` ⇒ `exit=1`; (b) `docker compose --env-file /dev/null config >/dev/null; echo "exit=$?"` ⇒ `exit≠0` (`MAI_API_TOKEN` obrigatório); (c) `docker compose --env-file tests/compose/ficticio.env config --format json \| jq -c '[.services[].ports[]?.host_ip] \| unique, [.services[] \| (.volumes // [])[] \| select(.type=="bind") \| .source]'` ⇒ só `"127.0.0.1"` e binds sem `$HOME`, `/`, banco real ou socket do Docker; `jq '.services[] \| {u: .user, p: .privileged, n: .network_mode, pid: .pid, cap: .cap_add}'` sem `privileged`, sem rede ou PID do host, sem capacidades extras e com UID ≠ 0; (d) com `tests/compose/ficticio.env`: `docker compose run --rm api mai-init-db --create` (banco sintético num volume nomeado, com `MAI_BACKUP_DIR` também em volume nomeado), depois `docker compose up -d api`, `curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8000/books` ⇒ `401` e `curl -fsS http://127.0.0.1:8000/health` ⇒ JSON só com `status` e `db`. | U8 |
| PKG-4 | O | CI e scripts: `.github/workflows/ci.yml` e `release.yml` (hoje só Python) passam a rodar G0–G5 e G7–G9; `Makefile` e `scripts/` sem Python | Conteúdo dos arquivos conferido; os mesmos comandos rodados localmente. A execução no GitHub fica em NR-1 até o usuário autorizar push | U8 |
| PKG-5 | O | Sem segredos, bancos nem binários de teste no build, na imagem e no pacote (C12; Segurança 1696, item 8) | `.dockerignore` contém `**/.env*`, `**/*.db`, `**/*.db-*`, `**/*.sqlite*`, `**/*.pem`, `**/*.key`, `**/id_*`, `rust/target`, `dist`, `.venv*`; `docker run --rm --entrypoint sh mai:a -c 'find /app "$(dirname "$(command -v mai-api)")" -xdev \( -name ".env*" -o -name "*.db" -o -name "*.db-*" -o -name "*.sqlite*" -o -name "*.pem" -o -name "*.key" -o -name "mai-fake-api" -o -path "*failpoints*" \) 2>/dev/null'` vazio; o mesmo `find` no diretório do pacote do desktop vazio. A busca cobre só o conteúdo do app, não os certificados do sistema (Segurança seq. 1722, item 10) | U8 |

### 3.10 Remoção do Python (por último)

| ID | Tipo | Critério | Verificação | Fatia |
| --- | --- | --- | --- | --- |
| PY-1 | O | Antes de apagar: EQ-1 a EQ-7 e VIS-1 satisfeitos e aprovados (REV-1) | Parecer registrado | U10 |
| PY-2 | O | Lista gerada por comando e mostrada ao usuário, com autorização explícita, inclusive do redesenho não commitado em `src/mai_qt` | Mensagem do usuário citada | U10 |
| PY-3 | O | Sem dependência operacional ou de desenvolvimento obrigatória do Python: `git ls-files '*.py'` vazio; `git grep -lE '^#!.*python'` vazio (VSDD N4); sem `pyproject.toml` e `uv.lock`; G0–G12 rodam com `python`/`python3` falsos no início do `PATH`, que registram qualquer chamada e saem com 127, e o registro termina vazio | Comandos e registro | U10 |
| PY-4 | O | A ferramenta externa de revisão VSDD (Python, fora do repositório) não é dependência do MAI | `grep -rn vsdd Makefile scripts .github rust` vazio. O alcance depende de D10 | U10 |

### 3.11 Revisões e entrega

| ID | Tipo | Critério | Verificação |
| --- | --- | --- | --- |
| REV-1 | O | VSDD Reviewer e Security & Privacy Reviewer aprovam esta matriz e as specs antes de qualquer implementação nova, e cada fatia antes da seguinte | Pareceres com o SHA-256 revisado |
| REV-2 | O | Revisão final conjunta sobre o candidato que fecha a migração, depois de PY-3 | Pareceres |
| REV-3 | NA | Push, merge, publicação ou instalação | Fora do fechamento; só com autorização específica do usuário. O código publicado (`8e9f7c8`) mantém a falha de trava até um commit e um push autorizados |

## 4. Não executado, ignorado ou bloqueado (NR)

NR-1 é uma lista viva. Toda fatia a atualiza, e nada sai dela sem evidência.

| Item | Situação em 2026-11-25 |
| --- | --- |
| `cargo test` ignorados | 3 no workspace e 4 com failpoints: o benchmark de L11 e os testes reais de `managed_protection`. Os nomes exatos entram na próxima rodada de gates |
| `tests/contract` `unix_stream` | Bloqueado nos sandboxes dos dois revisores (`PermissionError` ao criar AF_UNIX); passa só no ambiente do engenheiro |
| `tests/qt/` | Rascunho cancelado, fora de todo gate; apagado na U10 |
| R16.13 (Docker `rust-test`) | Não criado nem executado |
| `tesseract` real | Não instalado no host |
| Baseline Python (EQ-1) | Nada executado; o `.venv` é Python 3.14.10, e o CI usa 3.11 (diferença registrada, efeito não verificado); `unshare --net` sem rede ainda não testado aqui |
| Alvo não Linux (MP-4) | Não instalado; exige rede e autorização |
| CI do GitHub | Nunca rodou para o Rust; o workflow atual é só Python |
| GTK4 | Nada compilado; DnD no Wayland, Broadway, portais e AT-SPI não testados |
| Cópia por inspeção | Os cenários de AC-3 vêm do teste da Segurança com o SQLite 3.51.2 do Python, não com o SQLite embutido no Rust |
| `ruff` | Não rodado pelos revisores (só nos logs do engenheiro) |
| Auditoria de dependências | Nenhuma ferramenta instalada (D12) |
